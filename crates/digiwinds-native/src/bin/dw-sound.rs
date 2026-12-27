//! `dw-sound`: native low-latency sound server.
//!
//! EWI MIDI in (ALSA seq / WinMM via midir, or BLE-MIDI) -> digiwinds-core engine -> audio out
//! (cpal: ALSA, WASAPI, ASIO). Controlled from the keyboard console (default in a terminal;
//! `--plain` for log output) and by the web app over a localhost WebSocket. The console
//! remembers its settings in `<config dir>/digiwinds/console.json` and the device choices in
//! `devices.json`, so a headless box starts where it left off. With `--appliance` it also starts
//! with nothing plugged in and takes what comes.
//!
//! MIDI events carry the time they were played and are placed on the sample where that time
//! falls ([`digiwinds_native::timing`]), so timing does not depend on the buffer size.
//! The audio, MIDI and device handling is in [`digiwinds_native::engine`].

use std::cell::Cell;
use std::io::IsTerminal;
use std::net::TcpListener;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use digiwinds_app::library::Library;
use digiwinds_app::protocol;
use digiwinds_app::routing::Routing;
use digiwinds_app::session::{Session, Setup, Snapshot};
use digiwinds_app::settings;
use digiwinds_console::{Action, Console, DeviceSettings, Program, Settings, Status, AUTO_BUFFER, BLE};
use digiwinds_core::{parse_bank, EngineKind, EwiPatch};
use digiwinds_native::card::Card;
use digiwinds_native::control::{self, Host, Server};
use digiwinds_native::engine::{self, Engine, Mode};
use digiwinds_native::lan;
use digiwinds_native::parts::{devices_path, lock, setup_path, Parts};
use digiwinds_native::web;
use digiwinds_native::{rt, say, timing};

const DEFAULT_PORT: u16 = 7878;
/// The bank read without `--bank` if the configuration folder has none; see [`resolve_bank`].
const DEFAULT_BANK: &str = "testdata/factory/EWI4000_FactoryBank.syx";
/// The rate sounds are prepared for until the device's is known.
const ASSUMED_RATE: f32 = 48_000.0;

struct Options {
    /// Saved device choices with the command line's on top.
    devices: DeviceSettings,
    port: u16,
    bank: String,
    program: u8,
    breath_floor: u8,
    /// Engine and/or instrument, when given on the command line.
    instrument: Option<String>,
    /// More folders of sound documents.
    sounds: Vec<PathBuf>,
    /// Plain log output instead of the console.
    plain: bool,
    /// Lets local clients change things without the token.
    open_control: bool,
    /// Listen on the network too, for clients with the token.
    lan: bool,
    /// Clients on this network need no token.
    trusted: Option<lan::Network>,
    /// Nobody is there to choose devices or start the program again.
    appliance: bool,
    /// Print the card of the box that has these settings, and quit.
    card: Option<PathBuf>,
    /// Print the link to the web app and quit.
    web_link: bool,
    /// The file that says which inputs play which part, instead of the saved one.
    routing: Option<PathBuf>,
    /// The MIDI input was named on the command line.
    midi_given: bool,
    /// Values given explicitly (they override the console's saved settings).
    explicit: Explicit,
}

#[derive(Default)]
struct Explicit {
    program: bool,
    floor: bool,
}

fn main() {
    if let Err(e) = run() {
        eprintln!("dw-sound: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    timing::now_us();
    let mut opts = parse_args()?;
    if let Some(path) = &opts.card {
        let card = Card::read(path)?;
        print!("{}", if std::io::stdout().is_terminal() { card.drawn() } else { card.page() });
        return Ok(());
    }
    if opts.web_link {
        return print_web_link(&opts);
    }
    rt::prepare_process();
    opts.bank = resolve_bank(opts.bank);

    let bank = load_bank(&opts);
    let mut library = Library::factory();
    library.add_bank(&bank);
    for dir in settings::config_dir().map(|dir| dir.join("sounds")).iter().chain(&opts.sounds) {
        for problem in library.load_dir(dir) {
            eprintln!("sound not loaded: {problem}");
        }
    }
    let saved = setup_path(0).and_then(|p| settings::load_setup(&p)).unwrap_or_default();
    let (file, routing) = find_routing(&opts)?;
    let routed = routing.as_ref().is_some_and(|r| r.enabled && !r.parts.is_empty());
    let (mut session, stage, plan) = Session::new(library, saved, ASSUMED_RATE);
    apply_overrides(&mut session, &opts)?;
    let latch = stage.panic_latch();

    let mode = Mode { routed, unattended: opts.appliance };
    let (engine, applied) = match Engine::start(opts.devices.clone(), stage, plan.clone(), mode) {
        Ok(started) => started,
        // A saved device that is gone (an unplugged interface, an ASIO driver that was removed)
        // must not lock the user out of the Devices screen: start on the system default.
        Err((e, Some(stage))) if !opts.devices.host.is_empty() || !opts.devices.output.is_empty() => {
            eprintln!("audio: {e}\naudio: starting on the system's default output instead (change it with F4)");
            opts.devices.host.clear();
            opts.devices.output.clear();
            Engine::start(opts.devices.clone(), stage, plan, mode).map_err(|(e, _)| e)?
        }
        Err((e, _)) => return Err(e),
    };
    let engine = Arc::new(engine);
    session.set_devices(opts.devices.clone());
    if let Some(e) = applied.audio_error {
        say!("audio: {e}; it starts when there is one");
    } else {
        session.set_sample_rate(engine.info().sample_rate as f32);
    }
    println!("instrument: {}", session.sound().id);
    let parts = Parts::start(engine.clone(), session, latch, file);
    match routing {
        Some(routing) if routed => match parts.route(routing.clone()) {
            Ok(()) => {}
            Err(e) if opts.routing.is_some() => return Err(format!("routing: {e}")),
            // A saved one that no longer fits must not lock the user out.
            Err(e) => {
                say!("routing not used: {e}");
                parts.remember(routing);
                engine.unroute().unwrap_or_else(|e| say!("midi: {e}"));
            }
        },
        Some(routing) => parts.remember(routing),
        None => {}
    }
    let console_mode = !opts.plain && std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    if let Some(e) = applied.midi_error {
        // A port named just now is likely mistyped. One that was saved comes back when plugged in.
        if opts.midi_given && !console_mode && !opts.appliance {
            return Err(e);
        }
        say!("midi: {e} (it is used when it appears; the Devices screen, F4, has others)");
    }

    let address = if opts.lan { "0.0.0.0" } else { "127.0.0.1" };
    let listener = TcpListener::bind((address, opts.port)).map_err(|e| format!("bind {address}:{}: {e}", opts.port))?;
    let (path, token) = control_token()?;
    if opts.open_control {
        println!("control: ws://127.0.0.1:{}, open to every program on this machine", opts.port);
    } else {
        println!("control: ws://127.0.0.1:{}; changes need the token in {}", opts.port, path.display());
    }
    if opts.lan {
        let found: Vec<String> = lan::addresses().iter().map(|ip| format!("http://{ip}:{}", opts.port)).collect();
        let found = if found.is_empty() { "no address found".into() } else { found.join(", ") };
        say!("network: {found}, for devices with the token (dw-sound --lan --web-link shows a code to scan)");
    }
    if !web::APP.is_empty() {
        say!("web app: http://127.0.0.1:{} (dw-sound --web-link gives the link that may change things)", opts.port);
    }
    let server = Arc::new(Server {
        host: parts.clone(),
        token,
        open: opts.open_control,
        lan: opts.lan.then_some(opts.port),
        trusted: opts.trusted,
        app: web::APP,
    });
    std::thread::spawn(move || server.serve(listener));
    if !console_mode {
        println!("ready to play; Ctrl+C to quit.");
        loop {
            std::thread::park();
        }
    }
    run_console(&opts, &bank, engine, &parts)
}

/// The routing file and what is in it: the one of the command line, or the one saved. A MIDI input
/// named on the command line goes before a saved routing, which is then kept but off.
fn find_routing(opts: &Options) -> Result<(Option<PathBuf>, Option<Routing>), String> {
    let read = |path: &PathBuf| {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Routing::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    };
    if let Some(path) = &opts.routing {
        let routing = Routing { enabled: true, ..read(path)? };
        return Ok((Some(path.clone()), Some(routing)));
    }
    let Some(path) = settings::config_dir().map(|dir| dir.join("routing.json")) else { return Ok((None, None)) };
    let saved = path.exists().then(|| read(&path)).and_then(|r| r.map_err(|e| eprintln!("routing not used: {e}")).ok());
    let routing = saved.map(|r| Routing { enabled: r.enabled && !opts.midi_given, ..r });
    Ok((Some(path), routing))
}

/// The token a client needs to change things, made on first use.
fn control_token() -> Result<(std::path::PathBuf, String), String> {
    let path = settings::config_dir().ok_or("no home directory")?.join("control-token");
    let token = control::load_token(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((path, token))
}

/// Printed only when asked for: whoever has the link may control the instrument.
fn print_web_link(opts: &Options) -> Result<(), String> {
    if web::APP.is_empty() {
        return Err("this dw-sound was built without the web app (cargo feature `web`)".into());
    }
    if opts.lan {
        let token = control_token()?.1;
        let found = lan::addresses();
        let links: Vec<String> = found.iter().map(|ip| lan::link(ip, opts.port, Some(&token))).collect();
        let first = links.first().ok_or("this machine has no address on a local network")?;
        if std::io::stdout().is_terminal() {
            print!("{}", lan::drawn(first));
        }
        println!("{}", links.join("\n"));
        return Ok(());
    }
    let token = if opts.open_control { None } else { Some(control_token()?.1) };
    println!("{}", lan::link("127.0.0.1", opts.port, token.as_deref()));
    Ok(())
}

/// Command-line choices win over the saved setup.
fn apply_overrides(session: &mut Session, opts: &Options) -> Result<(), String> {
    if let Some(id) = &opts.instrument {
        session.select_id(id).map_err(|e| format!("{e}; try --help"))?;
    }
    if opts.explicit.program {
        let setup = session.snapshot().setup;
        let preset = session.library().of(EngineKind::Ewi, &setup.instrument).is_some();
        match session.set_program(opts.program) {
            Ok(_) if opts.instrument.is_none() && preset => {
                session.select(Some(setup.engine), Some("tenor-sax"), None)?;
            }
            Ok(_) => {}
            Err(e) => eprintln!("patch: {e}"),
        }
    }
    if opts.explicit.floor {
        session.set_floor(opts.breath_floor)?;
    }
    Ok(())
}

fn console_settings(setup: &Setup) -> Settings {
    Settings {
        engine: setup.engine,
        instrument: setup.instrument.clone(),
        program: setup.program,
        volume: setup.volume,
        floor: setup.floor,
        auto_audition: setup.auto_audition,
    }
}

/// Makes the console show what the session holds.
fn follow(console: &mut Console, snapshot: &Snapshot) {
    let setup = &snapshot.setup;
    if console.controller() != setup.controller {
        console.set_controller(setup.controller);
    }
    if console.fx() != setup.fx {
        console.set_fx(setup.fx);
    }
    console.set_tuning(setup.tuning);
    console.follow(&console_settings(setup));
    console.set_recording(snapshot.recording);
    console.set_pending(snapshot.pending);
}

/// The keyboard console on this terminal. It only asks: the session decides, and what the
/// console shows comes back from the session.
fn run_console(opts: &Options, bank: &[EwiPatch], engine: Arc<Engine>, parts: &Parts) -> Result<(), String> {
    // The part the console shows and changes. Panic and the devices concern them all.
    let shown = Cell::new(0usize);
    // A routing may have taken that part away.
    let shared = || {
        let mut sessions = parts.sessions();
        shown.set(shown.get().min(sessions.len() - 1));
        sessions.swap_remove(shown.get())
    };
    let programs: Vec<Program> = bank
        .iter()
        .map(|p| Program { display: p.internal_program.to_display().get(), name: p.name_string() })
        .collect();
    let (snapshot, sounds) = {
        let session = shared();
        let session = lock(&session);
        (session.snapshot(), digiwinds_console::listed(session.library()))
    };
    let mut console = Console::new(console_settings(&snapshot.setup), programs);
    console.set_sounds(sounds);
    let mut counted = parts.sessions().len();
    console.set_parts(1, counted);
    follow(&mut console, &snapshot);
    console.set_catalog(engine.catalog());
    console.set_device_settings(opts.devices.clone());
    let stats = engine.stats.clone();
    let mut apply = |console: &mut Console, action: Action| -> ControlFlow<()> {
        let session = shared();
        let current = || lock(&session);
        let result = match action {
            Action::Select { engine, instrument } => current().select(Some(engine), Some(&instrument), None).map(drop),
            Action::Program(display) => current().set_program(display).map(drop),
            Action::Volume(v) => current().set_volume(v),
            Action::BreathFloor(f) => current().set_floor(f),
            Action::Panic => {
                parts.sessions().iter().for_each(|s| lock(s).panic());
                Ok(())
            }
            Action::Record => {
                let mut session = current();
                let on = !session.snapshot().recording;
                session.record(on)
            }
            Action::PlayTake => {
                let mut session = current();
                if session.snapshot().playing.is_some() {
                    session.stop_playing()
                } else {
                    session.play_take(None)
                }
            }
            Action::Audition => current().audition(),
            Action::RefreshDevices => {
                console.set_catalog(engine.catalog());
                say!("devices: list refreshed");
                Ok(())
            }
            Action::Fx(params) => current().set_fx(params),
            Action::Controller(config) => current().set_controller(config),
            Action::Tuning(tuning) => current().set_tuning(tuning),
            Action::Calibrate => current().calibrate(),
            Action::CancelCalibration => {
                current().cancel_calibration();
                Ok(())
            }
            Action::ClearMonitor => {
                current().clear_monitor();
                Ok(())
            }
            Action::SwitchAtRest(on) => {
                current().set_switch_at_rest(on);
                Ok(())
            }
            Action::SwitchNow => current().switch_now(),
            Action::CancelSwitch => current().cancel_switch(),
            Action::AutoAudition(on) => {
                current().set_auto_audition(on);
                Ok(())
            }
            Action::ApplyDevices(devices) => {
                lock(&parts.sessions()[0]).request_devices(devices);
                Ok(())
            }
            Action::Command(mut message) => {
                message["part"] = (shown.get() + 1).into();
                protocol::apply(&parts.sessions(), &message).map(drop)
            }
            Action::Part(part) => {
                let parts = parts.sessions().len();
                shown.set((part - 1).min(parts - 1));
                console.set_parts(shown.get() + 1, parts);
                Ok(())
            }
            Action::Quit => return ControlFlow::Break(()),
        };
        if let Err(e) = result {
            say!("{e}");
        }
        ControlFlow::Continue(())
    };
    let mut devices_seen = 0;
    let mut presets_seen = None;
    let status = |console: &mut Console| {
        let inputs;
        let (calibration, breath, note) = {
            let session = shared();
            let now = parts.sessions().len();
            if now != counted {
                counted = now;
                console.set_parts(shown.get() + 1, now);
            }
            let session = lock(&session);
            follow(console, &session.snapshot());
            {
                let presets = session.presets();
                let presets = lock(&presets);
                if presets_seen != Some(presets.revision()) {
                    presets_seen = Some(presets.revision());
                    console.set_presets(&presets.view(session.library()));
                }
            }
            console.set_preset(&session.preset_view());
            inputs = session.monitor().to_vec();
            (session.calibration(), session.breath(), session.held())
        };
        let devices = lock(&parts.sessions()[0]).devices();
        if devices.finished != devices_seen {
            devices_seen = devices.finished;
            match devices.result {
                Ok(note) => console.devices_applied(devices.active, &note.unwrap_or_default()),
                Err(e) => console.devices_failed(&e),
            }
        }
        let info = engine.info();
        let frames = stats.callback_frames.load(Ordering::Relaxed);
        let budget_ns = if info.sample_rate > 0 { frames as f32 * 1e9 / info.sample_rate as f32 } else { 0.0 };
        Status {
            sample_rate: info.sample_rate,
            frames,
            output_latency_ms: stats.output_latency_us.load(Ordering::Relaxed) as f32 / 1000.0,
            // Smoothed callback work time (EMA); `work_ns_max` stays dedicated to the 200 ms web status window.
            load_percent: if budget_ns > 0.0 {
                stats.work_ns_avg.load(Ordering::Relaxed) as f32 / budget_ns * 100.0
            } else {
                0.0
            },
            breath,
            inputs,
            calibration: calibration.map(String::from),
            note,
            midi_port: info.midi_port,
            midi_events: stats.midi_events.load(Ordering::Relaxed),
            dropped: stats.dropped.load(Ordering::Relaxed),
            restarts: stats.restarts.load(Ordering::Relaxed),
            xruns: stats.dropouts(),
            audio_host: info.host,
            audio_device: info.device,
            midi_delay_ms: stats.delay_us.load(Ordering::Relaxed) as f32 / 1000.0,
            midi_late: stats.late_events.load(Ordering::Relaxed),
            midi_delay_auto: stats.midi_extra_us.load(Ordering::Relaxed) == timing::AUTO,
            timing_locked: stats.timing_locked.load(Ordering::Relaxed),
        }
    };
    digiwinds_native::tui::run(&mut console, &mut apply, status).map_err(|e| format!("console: {e}"))
}

/// Device choices from the command line; what is given overrides the saved devices.
#[derive(Default)]
struct DeviceArgs {
    host: Option<String>,
    output: Option<String>,
    buffer: Option<u32>,
    rate: Option<u32>,
    midi: Option<String>,
    delay_us: Option<Option<u32>>,
}

impl DeviceArgs {
    fn apply(self, d: &mut DeviceSettings) {
        if let Some(v) = self.host {
            d.host = v;
        }
        if let Some(v) = self.output {
            d.output = v;
        }
        if let Some(v) = self.buffer {
            d.buffer = v;
        }
        if let Some(v) = self.rate {
            d.rate = v;
        }
        if let Some(v) = self.midi {
            d.midi = v;
        }
        if let Some(v) = self.delay_us {
            d.midi_delay_us = v;
        }
    }
}

fn parse_args() -> Result<Options, String> {
    let mut opts = Options {
        devices: DeviceSettings::default(),
        port: DEFAULT_PORT,
        bank: DEFAULT_BANK.into(),
        program: 1,
        breath_floor: 0,
        instrument: None,
        sounds: Vec::new(),
        plain: false,
        open_control: false,
        lan: false,
        trusted: None,
        appliance: false,
        card: None,
        web_link: false,
        routing: None,
        midi_given: false,
        explicit: Explicit::default(),
    };
    let mut given = DeviceArgs::default();
    let mut args = std::env::args().skip(1).peekable();
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--in" => {
                let v = value()?;
                given.midi = Some(match v.parse::<usize>() {
                    Ok(index) => {
                        engine::midi_ports().get(index).cloned().ok_or("--in index out of range; see --help")?
                    }
                    Err(_) => v,
                });
            }
            "--ble" => {
                // The name filter is optional: `--ble` alone takes any BLE-MIDI device.
                given.midi = Some(match args.next_if(|next| !next.starts_with("--")) {
                    Some(name) => format!("{BLE}:{name}"),
                    None => BLE.to_string(),
                });
            }
            "--buffer" => {
                let v = value()?;
                given.buffer = Some(match v.as_str() {
                    "auto" => AUTO_BUFFER,
                    frames => frames.parse().ok().filter(|f| *f > 0).ok_or("--buffer expects frames or auto")?,
                });
            }
            "--host" => given.host = Some(value()?),
            "--device" => given.output = Some(value()?),
            "--rate" => given.rate = Some(value()?.parse().map_err(|_| "--rate expects Hz")?),
            "--midi-delay" => {
                let v = value()?;
                given.delay_us = Some(if v == "auto" {
                    None
                } else {
                    let ms: f32 = v.parse().map_err(|_| "--midi-delay expects milliseconds or auto")?;
                    Some((ms.max(0.0) * 1000.0) as u32)
                });
            }
            "--port" => opts.port = value()?.parse().map_err(|_| "--port expects a number")?,
            "--bank" => opts.bank = value()?,
            "--program" => {
                opts.program = value()?.parse().map_err(|_| "--program expects a display number 0-99")?;
                opts.explicit.program = true;
            }
            "--floor" => {
                opts.breath_floor = value()?.parse().map_err(|_| "--floor expects 0-100")?;
                opts.explicit.floor = true;
            }
            "--instrument" => opts.instrument = Some(value()?),
            "--sounds" => opts.sounds.push(value()?.into()),
            "--routing" => {
                opts.routing = Some(value()?.into());
            }
            "--open-control" => opts.open_control = true,
            "--lan" => opts.lan = true,
            "--trust" => opts.trusted = Some(value()?.parse().map_err(|e| format!("--trust: {e}"))?),
            "--appliance" => opts.appliance = true,
            "--card" => opts.card = Some(value()?.into()),
            "--web-link" => opts.web_link = true,
            "--plain" => opts.plain = true,
            "-h" | "--help" => {
                let library = Library::factory();
                let names = |engine| {
                    let sounds = library.listed().into_iter().filter(|s| s.engine() == engine);
                    sounds.map(|s| s.instrument.as_str()).collect::<Vec<_>>().join(", ")
                };
                println!(
                    "dw-sound [--in <midi port name or index> | --ble [device name]] [--buffer <frames | auto>] [--port <ws port, default {DEFAULT_PORT}>]\n         [--host <audio API>] [--device <output name>] [--rate <Hz>] [--midi-delay <ms | auto>]\n         [--bank <file.syx>] [--program <display 0-99>] [--floor <idle breath>]\n         [--instrument <id>] [--sounds <dir>] [--plain]\n         [--routing <file.json>] [--open-control] [--lan] [--trust <network>] [--web-link] [--appliance] [--card <settings>]\n\n--bank: an EWI bank file; without it EWI4000_FactoryBank.syx in the configuration folder (that of\n  console.json) if it is there, else testdata/factory/ in the current folder or beside the program\n--instrument: ewi | spectral | waveguide | hybrid | synth | <instrument> | <engine>:<instrument>\n  ewi:        {}\n  spectral:   {}\n  waveguide:  {}\n  hybrid:     {}\n  synth:      {}\n--sounds: load the sound documents in this folder too (they are read at the start)\n--routing: several MIDI inputs, up to two parts and pedals (see the README), from this file\n  instead of the one the web app's routing editor saves; its changes go to this file\n--open-control: let WebSocket clients change things without the token\n--lan: let other devices on your own network use the web app, with the token\n--trust: with --lan, devices on this network (such as 10.0.0.0/24) need no token: for a\n  box with a wireless network of its own\n--appliance: for a box that runs by itself: starts without an audio output or MIDI input and\n  uses them when they appear, on the best output there is unless one was chosen\n--card: draw the codes that join the wireless network of a box and open its controls, from the\n  box's settings file; written to a file, a page to print\n--web-link: print the address of the web app, with the token that lets it change things;\n  with --lan the address for another device, as a code to scan\n--plain: log output instead of the keyboard console (the console needs a terminal)\n--host: WASAPI, ASIO, ALSA, ... (ASIO needs --device: it has no default)\n--buffer: `auto` (default) starts small and grows where the output needs more; a number of\n  frames is kept, even if it stutters\n--midi-delay: every MIDI event is played at its exact time, later by one delay that is the same\n  for all. `auto` (default) finds the smallest delay that works for the MIDI link in use (about\n  one audio period for a USB port; more for BLE) and adapts as it changes. A number in ms is\n  a fixed margin on top of one audio period.\n\nChoices made on the Devices screen (F4) are saved and used the next time; the options above override them.\n\nAudio:",
                    names(EngineKind::Ewi),
                    names(EngineKind::Spectral),
                    names(EngineKind::Waveguide),
                    names(EngineKind::Hybrid),
                    names(EngineKind::Synth)
                );
                list_devices();
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument {other}; try --help")),
        }
    }
    if opts.routing.is_some() && given.midi.is_some() {
        return Err("--routing names the inputs; leave out --in and --ble".into());
    }
    opts.midi_given = given.midi.is_some();
    opts.devices = devices_path().and_then(|p| settings::load_devices(&p)).unwrap_or_default();
    given.apply(&mut opts.devices);
    Ok(opts)
}

fn list_devices() {
    let catalog = engine::catalog();
    for host in &catalog.hosts {
        println!("  {}{}", host.name, if host.name == catalog.default_host { " (default)" } else { "" });
        for output in &host.outputs {
            println!("    {output}");
        }
    }
    println!("MIDI inputs:");
    for (i, port) in catalog.midi_inputs.iter().enumerate() {
        println!("  [{i}] {port}");
    }
}

/// Without `--bank`: `EWI4000_FactoryBank.syx` in the configuration folder, else [`DEFAULT_BANK`],
/// relative to the current folder or beside the executable (`<exe dir>/testdata/...` in the Windows
/// zip, `<exe dir>/../share/digiwinds/testdata/...` in the AppImage).
fn resolve_bank(bank: String) -> String {
    if bank != DEFAULT_BANK {
        return bank;
    }
    let own = settings::config_dir().map(|dir| dir.join("EWI4000_FactoryBank.syx"));
    let beside = std::env::current_exe().ok().and_then(|exe| exe.parent().map(PathBuf::from));
    let beside =
        beside.iter().flat_map(|dir| [dir.join(DEFAULT_BANK), dir.join("../share/digiwinds").join(DEFAULT_BANK)]);
    own.into_iter()
        .chain([PathBuf::from(DEFAULT_BANK)])
        .chain(beside)
        .find(|p| p.exists())
        .map_or(bank, |p| p.to_string_lossy().into_owned())
}

fn load_bank(opts: &Options) -> Vec<EwiPatch> {
    let Ok(bytes) = std::fs::read(&opts.bank) else {
        if opts.bank == DEFAULT_BANK {
            println!("bank: none, playing the built-in sounds (--bank adds an EWI bank)");
        } else {
            println!("bank: {} cannot be read, playing the built-in sounds", opts.bank);
        }
        return vec![];
    };
    match parse_bank(&bytes) {
        Ok(bank) => bank.patches,
        Err(e) => {
            println!("patch: none ({}: {e})", opts.bank);
            vec![]
        }
    }
}
