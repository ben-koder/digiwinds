//! The one writer of musical state. Clients send requests here and read [`Snapshot`]s; the
//! session prepares sounds, hands them to the [`Stage`](crate::stage::Stage) and learns from its
//! receipts what is actually playing.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use digiwinds_core::perform::Tuning;
use digiwinds_core::render::{Model, Voice};
use digiwinds_core::synth::{ControllerConfig, FxParams, SynthExt};
use digiwinds_core::EngineKind;

use crate::demo;
use crate::devices::DeviceSettings;
use crate::document::{self, SoundDocument};
use crate::library::{program_id, Library, Origin, Sound};
use crate::player::Manner;
use crate::stage::{Captured, Command, Link, Plan, Played, Receipt, Stage, PHRASES};
use crate::take::{Header, Record, Take};
use crate::takes::{self, Shelf};

/// Console volume that plays at unity gain.
const UNITY_VOLUME: f32 = 80.0;
mod controller;
mod design;
mod devices;
mod presets;

pub use controller::controller_choices;
pub use design::DRAFT;
pub use devices::DeviceState;

/// The preset taken where the EWI engine or a closed draft has no sound to go back to.
const DEFAULT_PRESET: &str = "dw-lyric-reed";
/// Past sound changes remembered for receipts and takes.
const HISTORY: usize = 64;

/// The desired setup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setup {
    pub engine: EngineKind,
    pub instrument: String,
    /// EWI bank program (display number).
    pub program: u8,
    pub volume: u8,
    /// Volume of the band in a piece, beside the part's own.
    pub band: u8,
    /// Idle breath value mapped to zero.
    pub floor: u8,
    pub auto_audition: bool,
    pub controller: ControllerConfig,
    pub fx: FxParams,
    pub tuning: Tuning,
    pub octave: bool,
    /// Change sounds only once the player rests.
    pub switch_at_rest: bool,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            engine: EngineKind::Spectral,
            instrument: "trumpet".into(),
            program: 1,
            volume: 80,
            band: 55,
            floor: 0,
            auto_audition: true,
            controller: ControllerConfig::default(),
            fx: FxParams::default(),
            tuning: Tuning::default(),
            octave: false,
            switch_at_rest: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub setup: Setup,
    /// Revision of the latest sound asked for.
    pub revision: u64,
    /// A newer sound than the sounding one is on its way.
    pub pending: bool,
    pub recording: bool,
    /// The name of the take that is playing.
    pub playing: Option<String>,
}

/// A piece that is playing.
#[derive(Debug, Clone, PartialEq)]
pub struct Performing {
    pub id: String,
    pub at_s: f32,
    pub seconds: f32,
    /// The listener has the tune, and the band goes on.
    pub yours: bool,
}

/// What a tick turned up for the host to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// The sounding setup changed: save it.
    Persist(Setup),
    /// A take began, at this time on the host's clock.
    Recording {
        start_us: u64,
    },
    TakeReady(Take),
    /// Change devices, then call [`Session::devices_applied`].
    ApplyDevices(DeviceSettings),
    /// The devices changed: save them.
    PersistDevices(DeviceSettings),
    /// The presets changed: save this document.
    PersistPresets(serde_json::Value),
    Notice(String),
}

#[derive(Clone)]
struct Change {
    revision: u64,
    engine: EngineKind,
    instrument: String,
    program: u8,
    /// Identity and content of what was prepared.
    sound: Sound,
}

pub struct Session {
    library: Library,
    setup: Setup,
    link: Link,
    plan: Arc<Mutex<Plan>>,
    sample_rate: f32,
    /// The instrument each engine last played, so switching engines returns to it.
    last: [String; EngineKind::COUNT],
    /// A patch sent by an editor, played by the EWI engine instead of the bank program.
    history: Vec<Change>,
    revision: u64,
    active: u64,
    take: Option<Take>,
    /// A setting changed that needs no switch of sound.
    dirty: bool,
    devices: devices::Changes,
    design: Option<design::Design>,
    listening: controller::Listening,
    shelf: Arc<Mutex<Shelf>>,
    used: presets::Used,
    /// The host's event clock, in microseconds.
    clock: fn() -> u64,
    /// The take asked for last, while any is out.
    playing: Option<String>,
    /// Phrases the stage has not given back.
    phrases: usize,
    /// The piece asked for last with its length, while any is out.
    piece: Option<(String, f32)>,
    pieces: usize,
    /// When the recording began, until the host has been told.
    began: Option<u64>,
}

fn slot(engine: EngineKind) -> usize {
    EngineKind::ALL.iter().position(|&e| e == engine).unwrap_or(0)
}

fn gain(volume: u8) -> f32 {
    (f32::from(volume) / UNITY_VOLUME).powi(2)
}

impl Session {
    /// Creates the session and the stage it drives. `plan` is shared with the host, which
    /// rebuilds the stage from it when the sample rate changes.
    pub fn new(library: Library, mut setup: Setup, sample_rate: f32) -> (Session, Stage, Arc<Mutex<Plan>>) {
        setup.controller = ControllerConfig { breath_floor: setup.floor, ..setup.controller }.clamped();
        // Without a bank program to play (none is shipped), the synth starts on one of its presets.
        if setup.engine == EngineKind::Ewi
            && library.of(EngineKind::Ewi, &setup.instrument).is_none()
            && library.find(&program_id(setup.program)).is_none()
        {
            setup.instrument = DEFAULT_PRESET.into();
        }
        let mut last = ["tenor-sax", "tenor-sax", "tenor-sax", "dw-midnight-sax", "dw-lyric-reed"].map(String::from);
        if library.of(setup.engine, &setup.instrument).is_some() {
            last[slot(setup.engine)].clone_from(&setup.instrument);
        }
        let sound = resolve(&library, &setup);
        let plan = Plan {
            revision: 0,
            model: sound.model.clone(),
            manner: Manner::of(&sound),
            controller: setup.controller,
            fx: setup.fx,
            tuning: setup.tuning,
            octave: setup.octave,
            volume: gain(setup.volume),
        };
        let (stage, link) = Stage::new(sample_rate, &plan);
        let plan = Arc::new(Mutex::new(plan));
        let history = vec![Change {
            revision: 0,
            engine: setup.engine,
            instrument: setup.instrument.clone(),
            program: setup.program,
            sound,
        }];
        let session = Session {
            library,
            setup,
            link,
            plan: plan.clone(),
            sample_rate,
            last,
            history,
            revision: 0,
            active: 0,
            take: None,
            dirty: false,
            devices: devices::Changes::default(),
            design: None,
            listening: controller::Listening::default(),
            shelf: Arc::default(),
            used: presets::Used::default(),
            clock: || 0,
            playing: None,
            phrases: 0,
            piece: None,
            pieces: 0,
            began: None,
        };
        (session, stage, plan)
    }

    pub fn library(&self) -> &Library {
        &self.library
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            setup: self.setup.clone(),
            revision: self.revision,
            pending: self.active != self.revision,
            recording: self.take.is_some(),
            playing: self.playing.clone(),
        }
    }

    /// The sound asked for last.
    pub fn sound(&self) -> &Sound {
        &self.history[self.history.len() - 1].sound
    }

    /// Call when the stream's rate is known or changes: later voices are prepared for it.
    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        self.sample_rate = sample_rate;
    }

    /// Selects by engine and/or instrument. An instrument without an engine picks the engine
    /// that has it. With `expected`, the request is refused if the sound changed since that
    /// revision.
    pub fn select(
        &mut self,
        engine: Option<EngineKind>,
        instrument: Option<&str>,
        expected: Option<u64>,
    ) -> Result<u64, String> {
        if expected.is_some_and(|r| r != self.revision) {
            return Err("the sound was changed in the meantime".into());
        }
        let mut next = self.setup.clone();
        match instrument {
            None => {
                let engine = engine.ok_or("nothing to select")?;
                next.engine = engine;
                if engine != EngineKind::Ewi {
                    // The version of this instrument that was played last there, else the instrument.
                    let family = self.sound().family();
                    let of = |name: &str| self.library.of(engine, name).map(|(_, s)| s);
                    let last = &self.last[slot(engine)];
                    let same = Some(last.as_str()).filter(|l| of(l).is_some_and(|s| s.family() == family));
                    let named = [next.instrument.as_str(), family].into_iter().find(|name| of(name).is_some());
                    next.instrument = same.or(named).unwrap_or(last).to_string();
                }
            }
            Some(name) => {
                let has = |e| self.library.of(e, name).is_some();
                if !EngineKind::ALL.into_iter().any(has) {
                    return Err(format!("unknown instrument {name}"));
                }
                next.engine = match engine {
                    Some(e) if e == EngineKind::Ewi || has(e) => e,
                    Some(e) => return Err(format!("{name} has no {} sound", e.id())),
                    None if has(EngineKind::Synth) && self.setup.engine != EngineKind::Ewi => EngineKind::Synth,
                    None if has(EngineKind::Ewi) => EngineKind::Ewi,
                    None if has(EngineKind::Synth) => EngineKind::Synth,
                    None => {
                        let (sp, wg, hyb) =
                            (has(EngineKind::Spectral), has(EngineKind::Waveguide), has(EngineKind::Hybrid));
                        match self.setup.engine {
                            _ if !sp && !wg && hyb => EngineKind::Hybrid,
                            _ if !sp && wg => EngineKind::Waveguide,
                            _ if !wg && sp => EngineKind::Spectral,
                            EngineKind::Ewi | EngineKind::Synth => EngineKind::Spectral,
                            current => current,
                        }
                    }
                };
                next.instrument = name.into();
                if let Some((_, Sound { origin: Origin::Bank(display), .. })) = self.library.of(next.engine, name) {
                    next.program = *display;
                }
            }
        }
        self.commit(next)
    }

    /// Selects by id: an engine's (`waveguide`), a sound's (`waveguide:flute`), or an instrument's
    /// (`dw-midnight-sax`), which picks the engine that has it.
    pub fn select_id(&mut self, id: &str) -> Result<u64, String> {
        if let Some(engine) = EngineKind::from_id(id) {
            return self.select(Some(engine), None, None);
        }
        let found = self.library.find(id).map(|(_, s)| (s.engine(), s.instrument.clone()));
        match found {
            Some((engine, instrument)) => self.select(Some(engine), Some(&instrument), None),
            None => self.select(None, Some(id), None),
        }
    }

    pub fn set_program(&mut self, display: u8) -> Result<u64, String> {
        if self.library.find(&program_id(display)).is_none() {
            return Err(format!("no program {display} in the bank"));
        }
        let mut next = self.setup.clone();
        next.program = display;
        self.commit(next)
    }

    fn plan(&self) -> std::sync::MutexGuard<'_, Plan> {
        self.plan.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn send(&mut self, command: Command) -> Result<(), String> {
        self.link.commands.push(command).map_err(|_| "busy: the audio engine is not taking commands".to_string())
    }

    fn commit(&mut self, next: Setup) -> Result<u64, String> {
        let sound = resolve(&self.library, &next);
        if sound.model != self.plan().model {
            let voice = Voice::prepare(&sound.model, self.sample_rate);
            let revision = self.revision + 1;
            let manner = Manner::of(&sound);
            self.send(Command::Sound { revision, voice, manner, at_rest: next.switch_at_rest })?;
            self.revision = revision;
            let mut plan = self.plan();
            plan.revision = revision;
            plan.model = sound.model.clone();
            plan.manner = manner;
        }
        // The same audio under a new name needs no switch.
        if self.history.last().is_some_and(|c| c.revision == self.revision) {
            self.history.pop();
        }
        self.history.push(Change {
            revision: self.revision,
            engine: next.engine,
            instrument: next.instrument.clone(),
            program: next.program,
            sound,
        });
        if self.history.len() > HISTORY {
            self.history.remove(0);
        }
        let kept = next.instrument != DRAFT && next.engine != EngineKind::Ewi;
        if kept && self.library.of(next.engine, &next.instrument).is_some() {
            // Engines that have the instrument go along, but for one that was left on a version of it.
            let family = self.sound().family().to_string();
            for engine in EngineKind::ALL.into_iter().filter(|e| *e != EngineKind::Ewi) {
                let Some(_) = self.library.of(engine, &next.instrument) else { continue };
                let last = self.library.of(engine, &self.last[slot(engine)]);
                if engine == next.engine || last.is_none_or(|(_, s)| s.family() != family) {
                    self.last[slot(engine)].clone_from(&next.instrument);
                }
            }
        }
        self.setup = next;
        self.dirty |= self.active == self.revision;
        Ok(self.revision)
    }

    pub fn set_switch_at_rest(&mut self, on: bool) {
        self.setup.switch_at_rest = on;
        self.dirty = true;
    }

    /// Stops waiting for rest.
    pub fn switch_now(&mut self) -> Result<(), String> {
        self.send(Command::SwitchNow)
    }

    /// Gives up a sound that is waiting for rest.
    pub fn cancel_switch(&mut self) -> Result<(), String> {
        self.send(Command::CancelSwitch)
    }

    pub fn set_volume(&mut self, volume: u8) -> Result<(), String> {
        let volume = volume.min(100);
        self.send(Command::Volume(gain(volume)))?;
        self.setup.volume = volume;
        self.dirty = true;
        self.plan().volume = gain(volume);
        Ok(())
    }

    /// How loud the band of a piece is beside the lead.
    pub fn set_band(&mut self, volume: u8) -> Result<(), String> {
        let volume = volume.min(100);
        self.send(Command::Band(gain(volume)))?;
        self.setup.band = volume;
        self.dirty = true;
        Ok(())
    }

    pub fn set_controller(&mut self, config: ControllerConfig) -> Result<(), String> {
        let config = config.clamped();
        self.send(Command::Controller(config))?;
        self.setup.controller = config;
        self.dirty = true;
        self.setup.floor = config.breath_floor;
        self.plan().controller = config;
        Ok(())
    }

    pub fn set_floor(&mut self, floor: u8) -> Result<(), String> {
        let config = ControllerConfig { breath_floor: floor.min(100), ..self.setup.controller };
        self.set_controller(config)
    }

    pub fn set_fx(&mut self, fx: FxParams) -> Result<(), String> {
        self.send(Command::Fx(fx))?;
        self.setup.fx = fx;
        self.dirty = true;
        self.plan().fx = fx;
        Ok(())
    }

    pub fn set_tuning(&mut self, tuning: Tuning) -> Result<(), String> {
        let tuning = tuning.clamped();
        self.send(Command::Tuning(tuning))?;
        self.setup.tuning = tuning;
        self.dirty = true;
        self.plan().tuning = tuning;
        Ok(())
    }

    pub fn set_octave(&mut self, on: bool) -> Result<(), String> {
        self.send(Command::Octave(on))?;
        self.setup.octave = on;
        self.plan().octave = on;
        Ok(())
    }

    pub fn set_auto_audition(&mut self, on: bool) {
        self.setup.auto_audition = on;
        self.dirty = true;
    }

    /// Plays a short note of the current sound, unless the player is playing.
    pub fn audition(&mut self) -> Result<(), String> {
        let note = self.sound().ref_note;
        self.send(Command::Audition(note))
    }

    /// All sound off. Needs no queue space and no revision.
    pub fn panic(&mut self) {
        self.link.panic.fetch_add(1, Ordering::Release);
    }

    /// A channel message from a client.
    pub fn midi(&mut self, msg: u32) -> Result<(), String> {
        let generation = self.link.panic.load(Ordering::Acquire);
        self.send(Command::Midi { generation, msg })
    }

    /// The clock that times the MIDI messages of this host.
    pub fn set_clock(&mut self, clock: fn() -> u64) {
        self.clock = clock;
    }

    /// The takes at hand. Several parts of one host share a shelf.
    pub fn shelf(&self) -> Arc<Mutex<Shelf>> {
        self.shelf.clone()
    }

    pub fn share_shelf(&mut self, shelf: Arc<Mutex<Shelf>>) {
        self.shelf = shelf;
    }

    /// Plays a take (the newest if none is named) with the sound selected now, unless the player
    /// is playing.
    pub fn play_take(&mut self, name: Option<&str>) -> Result<(), String> {
        self.can_play()?;
        let (name, take) = {
            let shelf = self.shelf.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let name = name.or(shelf.newest()).ok_or("there is no take yet")?.to_string();
            (name.clone(), shelf.get(&name)?)
        };
        let phrase = takes::phrase(&take, self.sample_rate as u32)?;
        self.send(Command::Play(Box::new(phrase)))?;
        self.phrases += 1;
        self.playing = Some(name);
        Ok(())
    }

    /// Takes and pieces come back over a queue of this size.
    fn can_play(&self) -> Result<(), String> {
        match self.phrases + self.pieces < PHRASES {
            true => Ok(()),
            false => Err("busy: what was played last has not stopped yet".into()),
        }
    }

    /// Plays a piece of [`demo::pieces`]: its lead with the sound selected now, also when that
    /// changes, and the band around it. Whoever plays meanwhile takes the tune.
    pub fn play_piece(&mut self, id: &str) -> Result<(), String> {
        self.play_piece_alone(id, false)
    }

    /// [`Session::play_piece`], without the band if `alone`.
    pub fn play_piece_alone(&mut self, id: &str, alone: bool) -> Result<(), String> {
        self.can_play()?;
        let piece = demo::pieces().iter().find(|p| p.id == id).ok_or_else(|| format!("there is no piece {id}"))?;
        let mut performance = piece.prepare(&self.library, self.sample_rate, alone)?;
        performance.set_band(gain(self.setup.band));
        let seconds = performance.seconds();
        self.send(Command::Perform(Box::new(performance)))?;
        self.pieces += 1;
        self.piece = Some((id.into(), seconds));
        Ok(())
    }

    pub fn performing(&self) -> Option<Performing> {
        let (id, seconds) = self.piece.clone()?;
        let (at_s, yours) = self.link.shown.piece();
        Some(Performing { id, at_s, seconds, yours })
    }

    /// A key of a client, played by the simulated player; `loud` from 0 to 1.
    pub fn press(&mut self, note: u8, loud: f32) -> Result<(), String> {
        let generation = self.link.panic.load(Ordering::Acquire);
        self.send(Command::Press { generation, note, loud: loud.clamp(0.0, 1.0) })
    }

    pub fn shape(&mut self, loud: f32) -> Result<(), String> {
        self.send(Command::Shape(loud.clamp(0.0, 1.0)))
    }

    pub fn release(&mut self, note: u8) -> Result<(), String> {
        self.send(Command::Release(note))
    }

    /// Ends the take or the piece that is playing.
    pub fn stop_playing(&mut self) -> Result<(), String> {
        self.send(Command::StopPlaying)
    }

    /// Starts or stops recording now.
    pub fn record(&mut self, on: bool) -> Result<(), String> {
        match on {
            true => self.start_recording((self.clock)()),
            false if self.take.is_none() => Err("nothing is being recorded".into()),
            false => self.stop_recording(),
        }
    }

    pub fn start_recording(&mut self, now_us: u64) -> Result<(), String> {
        if self.take.is_some() {
            return Err("already recording".into());
        }
        let voice = Voice::prepare(&self.plan().model, self.sample_rate);
        self.send(Command::Record { voice, at_us: now_us })?;
        self.take = Some(Take::new(Header::new(self.sample_rate as u32, 1, "live", false)));
        self.began = Some(now_us);
        Ok(())
    }

    /// The take arrives from a later [`Session::tick`].
    pub fn stop_recording(&mut self) -> Result<(), String> {
        self.send(Command::StopRecording)
    }

    /// Collects what the stage sent back. Call regularly.
    pub fn tick(&mut self) -> Vec<Outcome> {
        let mut out = Vec::new();
        out.extend(self.next_device_request());
        if std::mem::take(&mut self.dirty) {
            if let Some(setup) = self.sounding_setup() {
                out.push(Outcome::Persist(setup));
            }
        }
        while self.link.retired.pop().is_ok() {}
        while let Ok(played) = self.link.played.pop() {
            match played {
                Played::Take(_) => self.phrases = self.phrases.saturating_sub(1),
                Played::Piece(_) => self.pieces = self.pieces.saturating_sub(1),
            }
        }
        if self.phrases == 0 {
            self.playing = None;
        }
        if self.pieces == 0 {
            self.piece = None;
        }
        out.extend(self.began.take().map(|start_us| Outcome::Recording { start_us }));
        while let Ok(heard) = self.link.heard.pop() {
            self.hear(heard);
        }
        // Receipts first: whatever was captured before a "stopped" receipt is then in the queue.
        let receipts: Vec<Receipt> = std::iter::from_fn(|| self.link.receipts.pop().ok()).collect();
        while let Ok(item) = self.link.captured.pop() {
            self.capture(item);
        }
        for receipt in receipts {
            match receipt {
                Receipt::Switched { revision, .. } => {
                    self.active = revision;
                    self.sound_arrived(revision);
                    if let Some(setup) = self.sounding_setup() {
                        out.push(Outcome::Persist(setup));
                    }
                }
                Receipt::Cancelled { .. } => {
                    self.sound_cancelled();
                    if let Some(setup) = self.sounding_setup() {
                        let sound = resolve(&self.library, &setup);
                        self.revision = self.active;
                        let mut plan = self.plan();
                        plan.revision = self.active;
                        plan.manner = Manner::of(&sound);
                        plan.model = sound.model;
                        drop(plan);
                        self.history.retain(|c| c.revision <= self.active);
                        self.setup = setup;
                        out.push(Outcome::Notice("switch cancelled".into()));
                    }
                }
                Receipt::RecordingStarted { exact } => {
                    if let Some(take) = &mut self.take {
                        take.header.exact_start = exact;
                    }
                    if !exact {
                        out.push(Outcome::Notice("recording started mid-note: the take is approximate".into()));
                    }
                }
                Receipt::RecordingStopped { frames } => {
                    if let Some(mut take) = self.take.take() {
                        take.records.push(Record::End { frame: frames });
                        out.push(Outcome::TakeReady(take));
                    }
                }
            }
        }
        out.extend(self.preset_notices().into_iter().map(Outcome::Notice));
        let presets = self.presets();
        let unsaved = presets.lock().unwrap_or_else(std::sync::PoisonError::into_inner).to_save();
        out.extend(unsaved.map(Outcome::PersistPresets));
        out
    }

    /// The setup with the sound that is actually playing.
    fn sounding_setup(&self) -> Option<Setup> {
        let change = self.history.iter().rev().find(|c| c.revision == self.active)?;
        // The draft is gone at the next start: its original is what to remember.
        let (engine, instrument) = match &self.design {
            Some(design) if change.instrument == DRAFT => {
                (design.original.engine(), design.original.instrument.clone())
            }
            _ => (change.engine, change.instrument.clone()),
        };
        Some(Setup { engine, instrument, program: change.program, ..self.setup.clone() })
    }

    fn capture(&mut self, item: Captured) {
        let sound = match item {
            Captured::Switched { frame, revision } => {
                self.history.iter().rev().find(|c| c.revision == revision).map(|c| sound_record(frame, &c.sound))
            }
            _ => None,
        };
        let Some(take) = &mut self.take else { return };
        let record = match item {
            Captured::Raw { t, m } => Record::Raw { t, m, arrival: None },
            Captured::Event { frame, ord, value } => Record::Event { frame, ord, value },
            Captured::Switched { frame, .. } => sound.unwrap_or(Record::Gap { frame, reason: "unknown sound".into() }),
            Captured::Controller { frame, config } => Record::Controller { frame, config },
            Captured::Fx { frame, fx, octave } => Record::Fx { frame, fx, octave },
            Captured::Tuning { frame, tuning } => Record::Tuning { frame, tuning },
            Captured::Panic { frame } => {
                // Values queued for a later tick were silenced with everything else.
                take.records.retain(|r| !matches!(r, Record::Event { frame: f, .. } if *f > frame));
                Record::Panic { frame }
            }
            Captured::Gap { frame } => Record::Gap { frame, reason: "the recorder fell behind".into() },
        };
        take.records.push(record);
    }
}

fn sound_record(frame: u64, sound: &Sound) -> Record {
    // Sounds that are not built in travel with the take.
    let travels = matches!(sound.origin, Origin::File(_));
    let doc = travels
        .then(|| SoundDocument::new(&sound.id, &sound.name, sound.family.as_deref(), sound.ref_note, &sound.model).ok())
        .flatten()
        .map(|d| SoundDocument { about: sound.about.clone(), ..d }.to_value());
    let silent = matches!(sound.model, Model::Ewi { patch: None, .. });
    let hash = (!silent).then(|| document::model_hash(&sound.model));
    Record::Sound { frame, id: sound.id.clone(), hash, document: doc, bend_range: sound.model.bend_range() }
}

/// The sound a setup means. An EWI engine without a preset plays the bank
/// program, and is silent without it.
fn resolve(library: &Library, setup: &Setup) -> Sound {
    if let Some((_, sound)) = library.of(setup.engine, &setup.instrument) {
        return sound.clone();
    }
    if setup.engine == EngineKind::Ewi {
        if let Some((_, sound)) = library.find(&program_id(setup.program)) {
            return sound.clone();
        }
    }
    let silent = Sound {
        id: "ewi".into(),
        instrument: setup.instrument.clone(),
        family: None,
        name: "no patch".into(),
        ref_note: 60,
        about: Default::default(),
        model: Model::Ewi { patch: None, ext: SynthExt::NONE },
        origin: Origin::Factory,
    };
    if setup.engine == EngineKind::Ewi {
        return silent;
    }
    // A saved instrument that is gone must not leave the player without a sound.
    library
        .of(setup.engine, "tenor-sax")
        .or_else(|| library.of(setup.engine, "dw-midnight-sax"))
        .or_else(|| library.of(setup.engine, "dw-lyric-reed"))
        .map_or(silent, |s| s.1.clone())
}

#[cfg(test)]
mod tests;
