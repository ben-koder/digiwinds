//! The parts of the instrument while it runs: their sessions, the routing that feeds them, and
//! what they ask of this machine (devices, files).
//!
//! The routing can be changed while playing. A part that was once needed stays in the engine and is
//! merely silent and out of sight when it is not, so taking it back is instant.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use digiwinds_app::devices::{DeviceSettings, AUTO_BUFFER, BUFFERS, MIDI_DELAYS_US, RATES};
use digiwinds_app::playing::Playing;
use digiwinds_app::protocol::{Shared, Signals};
use digiwinds_app::routing::Routing;
use digiwinds_app::session::{Outcome, Session};
use digiwinds_app::settings;
use digiwinds_app::take::Take;
use digiwinds_app::takes::{self, Entry};
use rtrb::RingBuffer;
use serde_json::{json, Value};

use crate::control::Host;
use crate::engine::{Engine, Lane, Packets, Stats, MIDI_RING};
use crate::inputs::{Inputs, PartInput, Pressed};
use crate::{say, timing};

const METERS_EVERY: Duration = Duration::from_millis(200);
/// How often the session collects what the audio thread sent back.
const SESSION_EVERY: Duration = Duration::from_millis(20);

pub fn lock<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The routing as it was last set, and where it is kept.
struct Kept {
    routing: Option<Routing>,
    /// Counts changes, so that a client cannot undo what it has not seen.
    revision: u64,
    file: Option<PathBuf>,
}

pub struct Parts {
    engine: Arc<Engine>,
    /// Every part the engine has. Only the first `active` are in use.
    sessions: Mutex<Vec<Shared>>,
    kept: Mutex<Kept>,
    inputs: Inputs,
    /// Silences the first part.
    first_latch: Arc<AtomicU64>,
    meters: Arc<Mutex<Value>>,
    /// Held while a routing takes effect: one at a time.
    changing: Mutex<()>,
}

impl Parts {
    /// One part, played by the engine's own MIDI input. `file` is where a routing is saved.
    pub fn start(
        engine: Arc<Engine>,
        mut first: Session,
        first_latch: Arc<AtomicU64>,
        file: Option<PathBuf>,
    ) -> Arc<Self> {
        first.set_clock(timing::now_us);
        if let Some(read) = presets_path().and_then(|path| settings::load_presets(&path)) {
            match read {
                Ok(presets) => first.share_presets(Arc::new(Mutex::new(presets))),
                Err(e) => keep_damaged_presets(&e),
            }
        }
        let shelf = first.shelf();
        std::thread::spawn(move || {
            let found = takes_dir().map(|dir| takes::in_folder(&dir)).unwrap_or_default();
            lock(&shelf).add_older(found);
        });
        let first: Shared = Arc::new(Mutex::new(first));
        keep_running(&first, &engine, 0);
        let (pressed, asked) = mpsc::channel();
        let parts = Arc::new(Self {
            inputs: Inputs::start(pressed, engine.stats.clone()),
            meters: meters(engine.clone()),
            engine,
            sessions: Mutex::new(vec![first]),
            kept: Mutex::new(Kept { routing: None, revision: 0, file }),
            first_latch,
            changing: Mutex::new(()),
        });
        let its = parts.clone();
        std::thread::spawn(move || {
            asked.iter().for_each(|asked| match asked {
                Pressed::NextSound(part) => its.next_sound(part),
                Pressed::Unused(msg) => {
                    let first = lock(&its.sessions)[0].clone();
                    lock(&first).press_button(msg);
                }
            });
        });
        parts
    }

    /// Keeps a routing for the editor without using it.
    pub fn remember(&self, mut routing: Routing) {
        routing.enabled = false;
        lock(&self.kept).routing = Some(routing);
    }

    /// The routing takes effect, or the engine's own MIDI input when it is off. Parts it leaves as
    /// they were play on.
    pub fn route(&self, routing: Routing) -> Result<(), String> {
        let _one = lock(&self.changing);
        self.change(routing)
    }

    fn change(&self, routing: Routing) -> Result<(), String> {
        routing.check()?;
        let library = lock(&lock(&self.sessions)[0]).library().clone();
        if let Some(sound) = routing.parts.iter().flat_map(|p| &p.sounds).find(|id| library.find(id).is_none()) {
            return Err(format!("there is no sound \"{sound}\""));
        }
        let before = lock(&self.kept).routing.as_ref().map_or(0, playing);
        let after = playing(&routing);
        if after > 0 {
            let mut lanes = Vec::new();
            let mut new = Vec::new();
            let have = lock(&self.sessions).len();
            for part in have..after {
                let saved = setup_path(part).and_then(|p| settings::load_setup(&p)).unwrap_or_default();
                let (mut session, stage, plan) =
                    Session::new(library.clone(), saved, self.engine.info().sample_rate as f32);
                session.set_clock(timing::now_us);
                {
                    let sessions = lock(&self.sessions);
                    let first = lock(&sessions[0]);
                    session.share_shelf(first.shelf());
                    session.share_presets(first.presets());
                }
                let (queue, midi_rx) = RingBuffer::new(MIDI_RING);
                new.push((session, PartInput { queue, panic: stage.panic_latch() }));
                lanes.push(Lane::new(stage, plan, midi_rx));
            }
            let mut first = None;
            if before == 0 {
                // What the old input held is let go.
                self.first_latch.fetch_add(1, Ordering::Release);
                let (queue, midi_rx) = RingBuffer::new(MIDI_RING);
                self.inputs.set_part(0, PartInput { queue, panic: self.first_latch.clone() });
                first = Some(midi_rx);
            }
            if first.is_some() || !lanes.is_empty() {
                self.engine.route(first, lanes)?;
            }
            for (session, input) in new {
                let session: Shared = Arc::new(Mutex::new(session));
                let mut sessions = lock(&self.sessions);
                self.inputs.set_part(sessions.len(), input);
                keep_running(&session, &self.engine, sessions.len());
                sessions.push(session);
            }
            let sessions = lock(&self.sessions).clone();
            for (session, part) in sessions.iter().zip(&routing.parts).skip(before) {
                if let Some(sound) = part.sounds.first() {
                    select_sound(&mut lock(session), sound).unwrap_or_else(|e| say!("{e}"));
                }
            }
            self.inputs.replace(routing.clone());
        } else if before > 0 {
            self.inputs.replace(Routing { sources: Vec::new(), parts: Vec::new(), ..routing.clone() });
            if let Err(e) = self.engine.unroute() {
                say!("midi: {e}");
            }
        }
        // A part that is taken away does not go on by itself.
        for session in lock(&self.sessions).iter().take(before.max(1)).skip(after.max(1)) {
            let mut session = lock(session);
            if session.snapshot().recording {
                session.record(false).ok();
            }
            session.stop_playing().ok();
            session.panic();
        }
        let mut kept = lock(&self.kept);
        kept.routing = Some(routing);
        kept.revision += 1;
        Ok(())
    }

    /// `routing.set`: takes effect, then is saved for the next start.
    fn set_routing(&self, msg: &Value) -> Result<(), String> {
        let routing = Routing::from_value(msg["routing"].clone())?;
        let _one = lock(&self.changing);
        if msg["revision"].as_u64().is_some_and(|seen| seen != lock(&self.kept).revision) {
            return Err("the routing was changed in the meantime".into());
        }
        self.change(routing.clone())?;
        let file = lock(&self.kept).file.clone().ok_or("in use, but not saved: no home directory")?;
        settings::save_routing(&file, &routing).map_err(|e| format!("in use, but not saved: {e}"))
    }

    /// The devices in use, and how the last change of them went.
    fn devices(&self) -> Value {
        let state = lock(&lock(&self.sessions)[0]).devices();
        let (note, problem) = match state.result {
            Ok(note) => (note, None),
            Err(e) => (None, Some(e)),
        };
        json!({
            "settings": settings::devices_to_json(&state.active),
            "changing": state.pending.is_some(),
            "note": note,
            "problem": problem,
        })
    }

    /// What there is to choose from. Asked for, not published: looking takes a moment.
    fn list_devices(&self) -> Value {
        let found = self.engine.catalog();
        let hosts = found.hosts.iter().map(|h| json!({ "name": h.name, "outputs": h.outputs }));
        let midi = found.midi_choices().into_iter().map(|(id, name)| json!({ "id": id, "name": name }));
        json!({
            "hosts": hosts.collect::<Vec<_>>(),
            "defaultHost": found.default_host,
            "midi": midi.collect::<Vec<_>>(),
            "buffers": std::iter::once(AUTO_BUFFER).chain(BUFFERS).collect::<Vec<_>>(),
            "rates": RATES,
            "midiDelaysUs": MIDI_DELAYS_US,
        })
    }

    /// `devices.set`: what `settings` does not name stays as it is.
    fn set_devices(&self, msg: &Value) -> Result<(), String> {
        let given = msg["settings"].as_object().ok_or("devices.set needs settings")?;
        let first = lock(&self.sessions)[0].clone();
        let mut session = lock(&first);
        let state = session.devices();
        let before = settings::devices_to_json(&state.pending.unwrap_or(state.active));
        let mut wanted = before.clone();
        for (name, value) in given {
            let slot = wanted.get_mut(name).ok_or_else(|| format!("no device setting \"{name}\""))?;
            *slot = value.clone();
        }
        let devices = settings::devices_from_json(&wanted);
        // A value of the wrong kind would be read as the default.
        if settings::devices_to_json(&devices) != wanted {
            return Err("not a value for these device settings".into());
        }
        session.request_devices(devices);
        Ok(())
    }

    /// The part's footswitch: the next sound of its list.
    fn next_sound(&self, part: usize) {
        let sounds = {
            let kept = lock(&self.kept);
            let route = kept.routing.as_ref().and_then(|r| r.parts.get(part));
            route.map(|p| p.sounds.clone()).unwrap_or_default()
        };
        let Some(session) = lock(&self.sessions).get(part).cloned() else { return };
        let mut session = lock(&session);
        let setup = session.snapshot().setup;
        let playing = sounds.iter().position(|id| {
            let found = session.library().find(id);
            found.is_some_and(|(_, s)| (s.engine(), &s.instrument) == (setup.engine, &setup.instrument))
        });
        let next = sounds.get(playing.map_or(0, |i| (i + 1) % sounds.len()));
        if let Some(Err(e)) = next.map(|id| select_sound(&mut session, id)) {
            say!("part {}: {e}", part + 1);
        }
    }
}

/// How many parts the routing plays; none when it is off.
fn playing(routing: &Routing) -> usize {
    if routing.enabled {
        routing.parts.len()
    } else {
        0
    }
}

impl Host for Parts {
    fn sessions(&self) -> Vec<Shared> {
        let active = lock(&self.kept).routing.as_ref().map_or(0, playing).max(1);
        lock(&self.sessions).iter().take(active).cloned().collect()
    }

    fn signals(&self) -> Signals {
        let (ports, inputs) = self.inputs.describe();
        let routing = {
            let kept = lock(&self.kept);
            json!({
                "revision": kept.revision,
                // Its name only: the rest is this machine's business.
                "file": kept.file.as_deref().and_then(Path::file_name).map(|n| n.to_string_lossy()),
                "routing": kept.routing,
                "inputs": inputs,
                "ports": ports,
            })
        };
        vec![
            ("devices".into(), self.devices()),
            ("meters".into(), lock(&self.meters).clone()),
            ("routing".into(), routing),
            ("routing.activity".into(), self.inputs.activity()),
        ]
    }

    fn command(&self, msg: &Value) -> Option<Result<Value, String>> {
        Some(match msg["type"].as_str()? {
            "routing.set" => self.set_routing(msg).map(|()| Value::Null),
            "devices.list" => Ok(self.list_devices()),
            "devices.set" => self.set_devices(msg).map(|()| Value::Null),
            _ => return None,
        })
    }
}

fn keep_running(session: &Shared, engine: &Arc<Engine>, part: usize) {
    let (session, engine) = (session.clone(), engine.clone());
    std::thread::spawn(move || run_session(&session, &engine, part));
}

fn select_sound(session: &mut Session, id: &str) -> Result<(), String> {
    let (_, sound) = session.library().find(id).ok_or_else(|| format!("no sound {id}"))?;
    let (engine, instrument) = (sound.engine(), sound.instrument.clone());
    session.select(Some(engine), Some(&instrument), None).map(drop)
}

/// Keeps the session up to date and does what it asks of the host.
/// `part` counts from 0; each part's setup is saved on its own.
fn run_session(session: &Shared, engine: &Arc<Engine>, part: usize) {
    let mut playing = Playing::default();
    loop {
        std::thread::sleep(SESSION_EVERY);
        let rate = engine.info().sample_rate;
        let (outcomes, busy) = {
            let mut session = lock(session);
            if rate > 0 {
                session.set_sample_rate(rate as f32);
            }
            let outcomes = session.tick();
            let now = session.snapshot();
            let busy = session.held().is_some() || now.recording || now.playing.is_some();
            (outcomes, busy)
        };
        if busy {
            playing.tell();
        }
        for outcome in outcomes {
            match outcome {
                // Opening devices can take seconds: the session keeps running meanwhile.
                Outcome::ApplyDevices(devices) => {
                    let (session, engine) = (session.clone(), engine.clone());
                    std::thread::spawn(move || {
                        let result = engine.apply(devices).map(|a| a.midi_error.map(|e| format!("MIDI: {e}")));
                        for outcome in lock(&session).devices_applied(result) {
                            match outcome {
                                Outcome::PersistDevices(devices) => {
                                    if let Err(e) = save_devices(&devices) {
                                        say!("devices not saved: {e}");
                                    }
                                }
                                Outcome::Notice(text) => say!("{text}"),
                                _ => {}
                            }
                        }
                    });
                }
                Outcome::PersistDevices(_) => {}
                Outcome::PersistPresets(document) => {
                    let saved = presets_path()
                        .ok_or_else(|| std::io::Error::other("no home directory"))
                        .and_then(|path| settings::save_presets(&path, &document));
                    if let Err(e) = saved {
                        say!("presets not saved: {e}");
                    }
                }
                Outcome::Persist(setup) => {
                    let saved = setup_path(part)
                        .ok_or_else(|| std::io::Error::other("no home directory"))
                        .and_then(|p| settings::save_setup(&p, &setup));
                    if let Err(e) = saved {
                        say!("settings not saved: {e}");
                    }
                }
                Outcome::Recording { start_us } => {
                    // The packets are those of the first part's player.
                    if let (0, Ok(mut packets)) = (part, engine.stats.packets.lock()) {
                        *packets = Some(Packets { start_us, list: Vec::new() });
                    }
                    say!("part {}: recording a take", part + 1);
                }
                Outcome::TakeReady(take) => {
                    let packets =
                        if part == 0 { engine.stats.packets.lock().ok().and_then(|mut p| p.take()) } else { None };
                    match save_take(&take, packets, part) {
                        Ok(path) => {
                            say!("take saved: {} (render it with dw-lab)", path.display());
                            let shelf = lock(session).shelf();
                            if let Ok(entry) = Entry::from_file(&path) {
                                lock(&shelf).add(entry);
                            }
                        }
                        Err(e) => say!("take not saved: {e}"),
                    }
                }
                Outcome::Notice(text) => say!("{text}"),
            }
        }
    }
}

/// Where a part's sound and settings are kept (parts count from 0).
pub fn setup_path(part: usize) -> Option<PathBuf> {
    let name = if part == 0 { "console.json".into() } else { format!("console-part{}.json", part + 1) };
    Some(settings::config_dir()?.join(name))
}

pub fn presets_path() -> Option<PathBuf> {
    Some(settings::config_dir()?.join("presets.json"))
}

/// The file is set aside, so that the next save does not end what may be mended by hand.
fn keep_damaged_presets(why: &str) {
    let Some(path) = presets_path() else { return };
    let aside = path.with_extension("json.damaged");
    match std::fs::rename(&path, &aside) {
        Ok(()) => say!("presets not read: {why}; the file is now {}", aside.display()),
        Err(_) => say!("presets not read: {why}"),
    }
}

pub fn takes_dir() -> Option<PathBuf> {
    Some(settings::data_dir()?.join("takes"))
}

/// `<data>/digiwinds/takes/take-YYYYMMDD-HHMMSS.jsonl` (UTC), with a MIDI file of the input
/// beside it, and over BLE the raw notifications as `….ble.txt` (see the `ble_capture` example).
fn save_take(take: &Take, packets: Option<Packets>, part: usize) -> std::io::Result<PathBuf> {
    let dir = takes_dir().ok_or_else(|| std::io::Error::other("no home directory"))?;
    std::fs::create_dir_all(&dir)?;
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let of = if part == 0 { String::new() } else { format!("-part{}", part + 1) };
    let path = dir.join(format!("take-{}{of}.jsonl", settings::utc_stamp(secs)));
    take.write(std::io::BufWriter::new(std::fs::File::create(&path)?))?;
    std::fs::write(path.with_extension("mid"), take.to_smf())?;
    if let Some(packets) = packets.filter(|p| !p.list.is_empty()) {
        let mut text =
            String::from("# BLE-MIDI notifications: arrival µs after the take's start, payload bytes (hex)\n");
        for (arrival_us, payload) in &packets.list {
            let bytes: Vec<String> = payload.iter().map(|b| format!("{b:02x}")).collect();
            text.push_str(&format!("{arrival_us} {}\n", bytes.join(" ")));
        }
        std::fs::write(path.with_extension("ble.txt"), text)?;
    }
    Ok(path)
}

pub fn devices_path() -> Option<PathBuf> {
    Some(settings::config_dir()?.join("devices.json"))
}

fn save_devices(devices: &DeviceSettings) -> std::io::Result<()> {
    let path = devices_path().ok_or_else(|| std::io::Error::other("no home directory"))?;
    settings::save_devices(&path, devices)
}

/// Device and load figures for the control clients. One thread samples them, so that several
/// clients do not take the peak load from each other.
fn meters(engine: Arc<Engine>) -> Arc<Mutex<Value>> {
    let latest = Arc::new(Mutex::new(Value::Null));
    let slot = latest.clone();
    std::thread::spawn(move || {
        let stats: Arc<Stats> = engine.stats.clone();
        let (mut last, mut callbacks_before) = (Instant::now(), 0);
        loop {
            std::thread::sleep(METERS_EVERY);
            let elapsed = last.elapsed().as_secs_f64();
            last = Instant::now();
            let callbacks = stats.callbacks.load(Ordering::Relaxed);
            let frames = stats.callback_frames.load(Ordering::Relaxed);
            let info = engine.info();
            let budget_ns = if info.sample_rate > 0 { frames as f64 * 1e9 / info.sample_rate as f64 } else { 0.0 };
            let work_ns = stats.work_ns_max.swap(0, Ordering::Relaxed) as f64;
            let meters = json!({
                "sampleRate": info.sample_rate,
                "requestedFrames": info.requested_frames,
                "callbackFrames": frames,
                "callbacksPerSecond": ((callbacks - callbacks_before) as f64 / elapsed).round(),
                "outputLatencyMs": stats.output_latency_us.load(Ordering::Relaxed) as f64 / 1000.0,
                "peakLoadPercent": if budget_ns > 0.0 { (work_ns / budget_ns * 1000.0).round() / 10.0 } else { 0.0 },
                "device": info.device,
                "audioApi": info.host,
                "midiDelayMs": stats.delay_us.load(Ordering::Relaxed) as f64 / 1000.0,
                "midiLate": stats.late_events.load(Ordering::Relaxed),
                "midiDelayAuto": stats.midi_extra_us.load(Ordering::Relaxed) == timing::AUTO,
                "midiPort": info.midi_port,
                "midiEvents": stats.midi_events.load(Ordering::Relaxed),
                "dropped": stats.dropped.load(Ordering::Relaxed),
                "xruns": stats.dropouts(),
                "restarts": stats.restarts.load(Ordering::Relaxed),
                "modelFaults": stats.faults.load(Ordering::Relaxed),
            });
            callbacks_before = callbacks;
            *lock(&slot) = meters;
        }
    });
    latest
}
