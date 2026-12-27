//! Keyboard console for DigiWinds: choose engine and instrument, set breath floor and
//! volume, and watch the performance, from a plain keyboard. Built for headless use (a
//! Raspberry Pi with a keyboard and an EWI): every command is a few keys and Enter, and
//! selections can be confirmed by ear (`auto audition`).
//!
//! Transport-free: hosts turn their key events into [`Key`], apply the returned [`Action`]s,
//! and draw [`Console::render`] into any ratatui frame. The native host uses crossterm; a
//! browser (or a remote terminal over the sound server's WebSocket) can drive the same state
//! machine with keys and show the frame as an ANSI stream.
//!
//! Commands (type, then Enter):
//!
//! | Keys | Does |
//! |---|---|
//! | `3` | instrument 3 (EWI engine: program 3) |
//! | `e 2` / `e` | engine 2 / next engine |
//! | `fl` | the instrument whose name starts with "fl" |
//! | `f 26` | breath floor (the EWI's idle breath value) |
//! | `v 80` | volume, 0–100 |
//! | `a` / `a 0` / `a 1` | audition now / automatic audition off / on |
//! | `r` | start / stop recording a take |
//! | `p 2` / `p` | show and change part 2 / the next part |
//! | `t` | play the newest take with the current sound / stop |
//! | `/` | the next version of this instrument, to compare them (acts at once) |
//! | `w 1` / `w 0` | change sounds once you rest / at once |
//! | `w` / `x` | switch now / give up a waiting switch |
//! | `q` | quit |
//!
//! Presets ([`digiwinds_app::presets`]) are used from anywhere with Alt and their digit, and made and
//! edited on their own screen.
//!
//! Immediate keys: ↑↓ instrument, ←→ engine, `/` next version, Tab next engine, PgUp/PgDn ±10, Space audition,
//! `+`/`-` volume, `?` help, Esc clears the line or (on an empty line) silences everything.

pub use digiwinds_app::devices::*;
use digiwinds_app::library::{Library, Origin};
use digiwinds_app::monitor::Row;
use digiwinds_app::session::DRAFT;
mod controller_view;
mod devices_view;
mod effects_view;
mod play_view;
mod presets_view;
mod theme;
mod widgets;

use std::collections::VecDeque;

use digiwinds_core::perform::Tuning;
use digiwinds_core::{ControllerConfig, EngineKind, FxParams};
use ratatui::layout::Rect;
use serde_json::Value;

use crate::controller_view::ControllerView;
use crate::devices_view::DevicesView;
use crate::effects_view::EffectsView;
use crate::presets_view::PresetsView;
use crate::widgets::Spot;

const MAX_INPUT: usize = 32;
const LOG_LINES: usize = 50;
const VOLUME_STEP: u8 = 5;
const PAGE: i32 = 10;
const EWI_PRESET_BASE: u16 = 101;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Backspace,
    Esc,
    Up,
    Down,
    Left,
    Right,
    Tab,
    PageUp,
    PageDown,
    /// A function key; F1-F5 switch screens.
    F(u8),
    /// Alt and a digit: the preset on that key.
    Preset(u8),
    /// Ctrl+C.
    Interrupt,
}

/// The screens, switched with F1-F5.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    /// F1: engine and instrument choice, meters, command line.
    Play,
    /// F2: the stereo effects all engines share.
    Effects,
    /// F3: combinations of settings under one key or MIDI button.
    Presets,
    /// F4: audio and MIDI devices; restarts the engine.
    Devices,
    /// F5: wind controller model, glide/bend/breath mapping, and what the controller sends.
    Controller,
}

impl Screen {
    pub const ALL: [Screen; 5] = [Screen::Play, Screen::Effects, Screen::Presets, Screen::Devices, Screen::Controller];

    fn label(self) -> &'static str {
        match self {
            Screen::Play => "Play",
            Screen::Effects => "Effects",
            Screen::Presets => "Presets",
            Screen::Devices => "Devices",
            Screen::Controller => "Controller",
        }
    }

    fn from_function_key(n: u8) -> Option<Screen> {
        Self::ALL.get((n as usize).checked_sub(1)?).copied()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseKind {
    /// Left button down, or a tap.
    Press,
    /// Moved with the button held.
    Drag,
    ScrollUp,
    ScrollDown,
}

/// A pointer event at a terminal cell (mouse, or touch where the terminal reports it as one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mouse {
    pub kind: MouseKind,
    pub col: u16,
    pub row: u16,
}

/// What a rendered area does when pressed; recorded while drawing, so hit testing always
/// matches what is on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    Tab(Screen),
    /// The next part.
    Part,
    Engine(usize),
    Item(u16),
    Volume,
    Hear,
    /// A setting of the screen shown, by row.
    Setting(usize, Spot),
    Apply,
    Refresh,
    /// By place in the list.
    Preset(usize),
    /// Of the preset shown.
    PresetSetting(usize),
    Capture,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Hit {
    pub(crate) rect: Rect,
    pub(crate) target: Target,
}

/// What the host must do. Selections are complete (engine + instrument), so hosts never need
/// the console's state to apply them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Select {
        engine: EngineKind,
        instrument: String,
    },
    /// EWI engine: load this display program (0–99) from the bank.
    Program(u8),
    Volume(u8),
    BreathFloor(u8),
    /// Play a short note so a selection can be heard (headless confirmation).
    Audition,
    /// All sound off.
    Panic,
    /// Start or stop recording a take.
    Record,
    /// Play the newest take with the sound selected now, or stop it.
    PlayTake,
    /// Apply device settings: restart the audio stream and/or MIDI input. The host answers with
    /// [`Console::devices_applied`] or [`Console::devices_failed`].
    ApplyDevices(DeviceSettings),
    /// List the audio and MIDI devices again ([`Console::set_catalog`]).
    RefreshDevices,
    /// Update the shared effects rack settings live on the audio thread.
    Fx(FxParams),
    /// Change sounds only once the player rests.
    SwitchAtRest(bool),
    /// Stop waiting for rest.
    SwitchNow,
    /// Give up a sound that is waiting for rest.
    CancelSwitch,
    /// The automatic-audition preference changed.
    AutoAudition(bool),
    /// Update wind-controller mapping settings live on the audio thread.
    Controller(ControllerConfig),
    /// Reference pitch and temperament.
    Tuning(Tuning),
    /// Go on with measuring how the player uses the controller: rest, play, done.
    Calibrate,
    CancelCalibration,
    ClearMonitor,
    /// Show and change this part (from 1). The host answers with [`Console::set_parts`].
    Part(usize),
    /// A message of [`digiwinds_app::protocol`], for the part shown: what presets are asked.
    Command(Value),
    Quit,
}

/// One program of the EWI bank, for the EWI engine's list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pub display: u8,
    pub name: String,
}

/// Live values the host shows; all optional in spirit (zero = unknown).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    pub sample_rate: u32,
    pub frames: u32,
    pub output_latency_ms: f32,
    pub load_percent: f32,
    /// Raw CC 2, 0–127.
    pub breath: u8,
    /// What the controller sends and what becomes of it.
    pub inputs: Vec<Row>,
    /// What the running calibration asks of the player: `rest` or `play`.
    pub calibration: Option<String>,
    pub note: Option<u8>,
    pub midi_port: String,
    pub midi_events: u64,
    pub dropped: u64,
    pub restarts: u32,
    /// Dropouts since the stream in use has settled.
    pub xruns: u64,
    pub audio_host: String,
    pub audio_device: String,
    /// Delay MIDI events are given (one audio period plus margin), and how many missed it.
    pub midi_delay_ms: f32,
    pub midi_late: u64,
    /// The delay is found by the program (else a fixed margin was chosen).
    pub midi_delay_auto: bool,
    pub timing_locked: bool,
}

/// The settings a host may persist and restore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub engine: EngineKind,
    pub instrument: String,
    pub program: u8,
    pub volume: u8,
    pub floor: u8,
    pub auto_audition: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            engine: EngineKind::Ewi,
            instrument: "tenor-sax".into(),
            program: 1,
            volume: 80,
            floor: 0,
            auto_audition: true,
        }
    }
}

struct Item {
    number: u16,
    name: String,
    selected: bool,
}

/// A sound to choose from, built in or loaded; the programs of a bank are told apart.
#[derive(Debug, Clone)]
pub struct Listed {
    pub engine: EngineKind,
    pub id: String,
    pub name: String,
    /// The instrument it is another version of; also what it plays on other engines.
    pub family: Option<String>,
}

impl Listed {
    fn family(&self) -> &str {
        self.family.as_deref().unwrap_or(&self.id)
    }
}

/// What a library offers, each instrument followed by its versions.
pub fn listed(library: &Library) -> Vec<Listed> {
    let sounds = library.listed().into_iter().filter(|s| s.id != DRAFT && !matches!(s.origin, Origin::Bank(_)));
    sounds
        .map(|s| Listed {
            engine: s.engine(),
            id: s.instrument.clone(),
            name: library.title(s),
            family: s.family.clone(),
        })
        .collect()
}

pub struct Console {
    settings: Settings,
    programs: Vec<Program>,
    last_spectral: String,
    last_waveguide: String,
    last_hybrid: String,
    last_synth: String,
    /// A built-in synth preset or a loaded EWI sound.
    last_ewi_sound: Option<String>,
    /// What can be chosen, in the order it is shown.
    sounds: Vec<Listed>,
    pending: bool,
    preset_overwrote_patch: bool,
    input: String,
    message: String,
    help: bool,
    log: VecDeque<String>,
    recording: bool,
    /// The part shown, from 1, and how many there are.
    part: usize,
    parts: usize,
    /// Another part was chosen; its state is still to come.
    moved: bool,
    screen: Screen,
    hits: Vec<Hit>,
    devices: DevicesView,
    effects: EffectsView,
    controller: ControllerView,
    presets: PresetsView,
}

impl Console {
    pub fn new(settings: Settings, programs: Vec<Program>) -> Self {
        let sounds = listed(&Library::factory());
        let chosen = |engine| sounds.iter().any(|s| s.engine == engine && s.id == settings.instrument);
        let last = |engine, else_: &str| if chosen(engine) { settings.instrument.clone() } else { else_.into() };
        let last_spectral = last(EngineKind::Spectral, "tenor-sax");
        let last_waveguide = last(EngineKind::Waveguide, "tenor-sax");
        let last_hybrid = last(EngineKind::Hybrid, "dw-midnight-sax");
        let last_synth = last(EngineKind::Synth, "dw-lyric-reed");
        let last_ewi_sound = chosen(EngineKind::Ewi).then(|| settings.instrument.clone());
        let floor = settings.floor;
        Self {
            preset_overwrote_patch: last_ewi_sound.is_some(),
            settings,
            programs,
            last_spectral,
            last_waveguide,
            last_hybrid,
            last_synth,
            last_ewi_sound,
            sounds,
            pending: false,
            input: String::new(),
            message: "Type a number and Enter to choose; ? for help.".into(),
            help: false,
            log: VecDeque::new(),
            recording: false,
            part: 1,
            parts: 1,
            moved: false,
            screen: Screen::Play,
            hits: Vec::new(),
            devices: DevicesView::new(),
            effects: EffectsView::new(),
            controller: ControllerView::new(floor),
            presets: PresetsView::default(),
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn fx(&self) -> FxParams {
        self.effects.params()
    }

    pub fn set_fx(&mut self, params: FxParams) {
        self.effects.set_params(params);
    }

    pub fn controller(&self) -> ControllerConfig {
        self.controller.config()
    }

    pub fn set_controller(&mut self, cfg: ControllerConfig) {
        self.settings.floor = cfg.breath_floor;
        self.controller.set_config(cfg);
    }

    pub fn tuning(&self) -> Tuning {
        self.controller.tuning()
    }

    pub fn set_tuning(&mut self, tuning: Tuning) {
        self.controller.set_tuning(tuning);
    }

    /// The signal `presets` of [`digiwinds_app::protocol`].
    pub fn set_presets(&mut self, view: &Value) {
        self.presets.set(view);
    }

    /// The signal `partN.preset` of the part shown.
    pub fn set_preset(&mut self, view: &Value) {
        self.presets.set_used(view);
    }

    /// What can be chosen, instead of the built-in sounds: see [`listed`].
    pub fn set_sounds(&mut self, sounds: Vec<Listed>) {
        self.sounds = sounds;
    }

    fn sound(&self, engine: EngineKind, id: &str) -> Option<&Listed> {
        self.sounds.iter().find(|s| s.engine == engine && s.id == id)
    }

    /// Whether `engine` has a sound of its own for `id`.
    fn has(&self, engine: EngineKind, id: &str) -> bool {
        self.sound(engine, id).is_some()
    }

    /// The instrument that `id` is a version of, or itself.
    fn family_of(&self, engine: EngineKind, id: &str) -> String {
        self.sound(engine, id).map_or(id, Listed::family).into()
    }

    fn last(&mut self, engine: EngineKind) -> &mut String {
        match engine {
            EngineKind::Waveguide => &mut self.last_waveguide,
            EngineKind::Hybrid => &mut self.last_hybrid,
            EngineKind::Synth => &mut self.last_synth,
            _ => &mut self.last_spectral,
        }
    }

    /// An EWI sound that stands in for the bank program.
    fn is_ewi_sound(&self, id: &str) -> bool {
        self.has(EngineKind::Ewi, id)
    }

    /// A sound that was asked for is not sounding yet.
    pub fn set_pending(&mut self, pending: bool) {
        self.pending = pending;
    }

    /// Takes over the values the host holds: it is the authority, the console only shows them.
    pub fn follow(&mut self, settings: &Settings) {
        self.sync(settings.engine, &settings.instrument);
        if std::mem::take(&mut self.moved) {
            self.message = format!("Part {}: {}", self.part, self.selection_name());
        }
        self.settings.program = settings.program;
        self.settings.volume = settings.volume;
        self.settings.floor = settings.floor;
        self.settings.auto_audition = settings.auto_audition;
    }

    /// The host shows `part` (from 1) of `parts`; [`Console::follow`] brings its state.
    pub fn set_parts(&mut self, part: usize, parts: usize) {
        self.moved = part != self.part;
        // What the other part did to its patch is not known here.
        self.preset_overwrote_patch |= self.moved;
        (self.part, self.parts) = (part, parts);
    }

    fn choose_part(&mut self, part: usize) -> Vec<Action> {
        if self.parts == 1 {
            return self.fail("There is one part; a second needs --routing.".into());
        }
        if !(1..=self.parts).contains(&part) {
            return self.fail(format!("No part {part}; there are {}.", self.parts));
        }
        vec![Action::Part(part)]
    }

    fn next_part(&mut self) -> Vec<Action> {
        self.choose_part(self.part % self.parts + 1)
    }

    /// Follow a change made elsewhere (the web app). Returns true if anything changed.
    pub fn sync(&mut self, engine: EngineKind, instrument: &str) -> bool {
        // The EWI engine also plays the bank program with an instrument it has no sound of.
        let valid = engine == EngineKind::Ewi || self.has(engine, instrument);
        if !valid || (engine, instrument) == (self.settings.engine, self.settings.instrument.as_str()) {
            return false;
        }
        self.remember(engine, instrument);
        self.settings.engine = engine;
        self.settings.instrument = instrument.into();
        self.message = format!("Selected elsewhere: {}", self.selection_name());
        true
    }

    /// The host reports whether a take is being recorded (shown in the header).
    pub fn set_recording(&mut self, on: bool) {
        self.recording = on;
    }

    pub fn log(&mut self, line: impl Into<String>) {
        if self.log.len() == LOG_LINES {
            self.log.pop_front();
        }
        self.log.push_back(line.into());
    }

    pub fn screen(&self) -> Screen {
        self.screen
    }

    /// The programs of the bank that is loaded.
    pub fn set_programs(&mut self, programs: Vec<Program>) {
        self.programs = programs;
    }

    /// The devices are not chosen in this console but at the place this says.
    pub fn devices_elsewhere(&mut self, place: &'static str) {
        self.devices.elsewhere = Some(place);
    }

    /// The device lists (see [`Action::RefreshDevices`]).
    pub fn set_catalog(&mut self, catalog: DeviceCatalog) {
        self.devices.set_catalog(catalog);
    }

    /// The device settings the engine runs with (also what the device screen starts from).
    pub fn set_device_settings(&mut self, settings: DeviceSettings) {
        self.devices.set_applied(settings);
    }

    pub fn device_settings(&self) -> &DeviceSettings {
        self.devices.settings()
    }

    /// The engine restarted with `settings`. `note` (a warning, say) is shown on the device screen.
    pub fn devices_applied(&mut self, settings: DeviceSettings, note: &str) {
        self.devices.set_applied(settings);
        self.devices.status = if note.is_empty() {
            "Engine restarted with the new settings.".into()
        } else {
            format!("Engine restarted. {note}")
        };
        self.message = "Devices applied.".into();
    }

    /// The engine could not apply the draft (the previous devices were put back).
    pub fn devices_failed(&mut self, error: &str) {
        self.devices.status = format!("Not applied: {error}");
        self.message = "Devices not applied; see the Devices screen (F4).".into();
    }

    pub fn step_screen(&mut self, delta: i32) {
        let all = Screen::ALL;
        let cur = all.iter().position(|&s| s == self.screen).unwrap_or(0) as i32;
        self.screen = all[(cur + delta).rem_euclid(all.len() as i32) as usize];
    }

    pub fn key(&mut self, key: Key) -> Vec<Action> {
        if let Key::F(n) = key {
            if let Some(screen) = Screen::from_function_key(n) {
                self.screen = screen;
            }
            return vec![];
        }
        match (self.screen, key) {
            (_, Key::Interrupt) => vec![Action::Quit],
            (_, Key::Preset(digit)) => self.presets.use_key(digit),
            (Screen::Play, key) => self.play_key(key),
            (Screen::Presets, Key::Esc) if !self.presets.busy() => {
                self.screen = Screen::Play;
                vec![]
            }
            (Screen::Presets, Key::Char('p')) if self.parts > 1 && !self.presets.busy() => self.next_part(),
            (Screen::Presets, key) => self.presets.key(key),
            (Screen::Effects, Key::Esc) => {
                self.screen = Screen::Play;
                vec![]
            }
            (Screen::Effects | Screen::Controller, Key::Char('p')) if self.parts > 1 => self.next_part(),
            (Screen::Effects, key) => self.effects.key(key),
            (Screen::Devices, key) => self.devices.key(key),
            (Screen::Controller, Key::Esc) => {
                self.screen = Screen::Play;
                vec![]
            }
            (Screen::Controller, key) => {
                let actions = self.controller.key(key);
                self.settings.floor = self.controller.config().breath_floor;
                actions
            }
        }
    }

    /// A setting of the screen shown is pressed, or turned with the wheel (`turn`).
    fn setting(&mut self, row: usize, spot: Spot, turn: Option<i32>) -> Vec<Action> {
        match (self.screen, turn) {
            (Screen::Effects, None) => self.effects.press(row, spot),
            (Screen::Effects, Some(by)) => self.effects.scroll(row, by),
            (Screen::Devices, turn) => {
                match turn {
                    None => self.devices.press(row, spot),
                    Some(by) => self.devices.scroll(row, by),
                }
                vec![]
            }
            (Screen::Controller, turn) => {
                let actions = match turn {
                    None => self.controller.press(row, spot),
                    Some(by) => self.controller.scroll(row, by),
                };
                self.settings.floor = self.controller.config().breath_floor;
                actions
            }
            (Screen::Play | Screen::Presets, _) => vec![],
        }
    }

    /// A pointer event. Hit testing uses what the last [`Console::render`] drew.
    pub fn mouse(&mut self, mouse: Mouse) -> Vec<Action> {
        let hit = self
            .hits
            .iter()
            .rev()
            .find(|h| h.rect.contains(ratatui::layout::Position::new(mouse.col, mouse.row)))
            .copied();
        let Some(Hit { rect, target }) = hit else { return vec![] };
        match (mouse.kind, target) {
            (MouseKind::Press, Target::Tab(screen)) => {
                self.screen = screen;
                vec![]
            }
            (MouseKind::Press, Target::Part) => self.next_part(),
            (MouseKind::Press, Target::Engine(i)) => {
                let engine = EngineKind::ALL[i.min(EngineKind::ALL.len() - 1)];
                self.switch_engine(engine)
            }
            (MouseKind::Press, Target::Item(n)) => self.choose_number(n as i32),
            (MouseKind::Press | MouseKind::Drag, Target::Volume) => {
                let span = rect.width.saturating_sub(1).max(1) as f32;
                let at = (mouse.col.saturating_sub(rect.x)) as f32 / span;
                let volume = (at * 100.0).round().clamp(0.0, 100.0) as u8;
                if volume == self.settings.volume {
                    vec![]
                } else {
                    self.set_volume(volume)
                }
            }
            (MouseKind::Press, Target::Hear) => vec![Action::Audition],
            (MouseKind::ScrollUp | MouseKind::ScrollDown, Target::Volume) => {
                let up = mouse.kind == MouseKind::ScrollUp;
                let volume = if up {
                    self.settings.volume.saturating_add(VOLUME_STEP)
                } else {
                    self.settings.volume.saturating_sub(VOLUME_STEP)
                };
                self.set_volume(volume)
            }
            (MouseKind::Press, Target::Setting(row, spot)) => self.setting(row, spot, None),
            (MouseKind::ScrollUp, Target::Setting(row, spot)) => self.setting(row, spot, Some(1)),
            (MouseKind::ScrollDown, Target::Setting(row, spot)) => self.setting(row, spot, Some(-1)),
            (MouseKind::Press, Target::Apply) => self.devices.press_apply(),
            (MouseKind::Press, Target::Refresh) => self.devices.press_refresh(),
            (MouseKind::Press, target @ (Target::Preset(_) | Target::PresetSetting(_) | Target::Capture)) => {
                self.presets.press(target)
            }
            (MouseKind::ScrollUp, _) if self.screen == Screen::Presets => self.presets.key(Key::Up),
            (MouseKind::ScrollDown, _) if self.screen == Screen::Presets => self.presets.key(Key::Down),
            (MouseKind::ScrollUp, _) if self.screen == Screen::Play => self.step_item(-1),
            (MouseKind::ScrollDown, _) if self.screen == Screen::Play => self.step_item(1),
            _ => vec![],
        }
    }

    fn play_key(&mut self, key: Key) -> Vec<Action> {
        let empty = self.input.is_empty();
        match key {
            Key::Interrupt => vec![Action::Quit],
            Key::Enter => {
                let line = std::mem::take(&mut self.input);
                self.command(line.trim())
            }
            Key::Backspace => {
                self.input.pop();
                vec![]
            }
            Key::Esc if !empty => {
                self.input.clear();
                vec![]
            }
            Key::Esc => {
                self.message = "All sound off.".into();
                vec![Action::Panic]
            }
            Key::Up => self.step_item(-1),
            Key::Down => self.step_item(1),
            Key::PageUp => self.step_item(-PAGE),
            Key::PageDown => self.step_item(PAGE),
            Key::Left => self.step_engine(-1),
            Key::Right | Key::Tab => self.step_engine(1),
            Key::Char('?') if empty => {
                self.help = !self.help;
                vec![]
            }
            Key::Char(' ') if empty => vec![Action::Audition],
            Key::Char('/') if empty => self.next_version(),
            Key::Char('+') if empty => self.set_volume(self.settings.volume.saturating_add(VOLUME_STEP)),
            Key::Char('-') if empty => self.set_volume(self.settings.volume.saturating_sub(VOLUME_STEP)),
            Key::Char(c) if !c.is_control() => {
                if self.input.len() < MAX_INPUT {
                    self.input.push(c);
                }
                vec![]
            }
            Key::Char(_) | Key::F(_) | Key::Preset(_) => vec![],
        }
    }

    fn command(&mut self, line: &str) -> Vec<Action> {
        if line.is_empty() {
            return vec![];
        }
        let lower = line.to_lowercase();
        let (head, arg) = match lower.find(|c: char| c.is_ascii_digit() || c.is_whitespace()) {
            Some(i) => (lower[..i].trim(), lower[i..].trim()),
            None => (lower.as_str(), ""),
        };
        let number = arg.parse::<i32>().ok();
        match (head, number) {
            ("", _) => match lower.parse::<i32>() {
                Ok(n) => self.choose_number(n),
                Err(_) => self.unknown(line),
            },
            ("e", None) if arg.is_empty() => self.step_engine(1),
            ("e", Some(n)) => match EngineKind::ALL.get((n as usize).wrapping_sub(1)) {
                Some(&engine) => self.switch_engine(engine),
                None => self.fail(format!("No engine {n}; there are {}.", EngineKind::ALL.len())),
            },
            ("f", Some(n)) if (0..=100).contains(&n) => {
                self.settings.floor = n as u8;
                self.controller.set_breath_floor(n as u8);
                self.message = format!("Breath floor {n}.");
                vec![Action::BreathFloor(n as u8)]
            }
            ("v", Some(n)) if (0..=100).contains(&n) => self.set_volume(n as u8),
            ("a", None) if arg.is_empty() => vec![Action::Audition],
            ("a", Some(n @ (0 | 1))) => {
                self.settings.auto_audition = n == 1;
                self.message = format!("Automatic audition {}.", if n == 1 { "on" } else { "off" });
                vec![Action::AutoAudition(n == 1)]
            }
            ("r", None) if arg.is_empty() => vec![Action::Record],
            ("t", None) if arg.is_empty() => vec![Action::PlayTake],
            ("p", None) if arg.is_empty() => self.next_part(),
            ("p", Some(n)) => self.choose_part(usize::try_from(n).unwrap_or(0)),
            ("w", Some(n @ (0 | 1))) => {
                self.message = format!("Change sounds {}.", if n == 1 { "once you rest" } else { "at once" });
                vec![Action::SwitchAtRest(n == 1)]
            }
            ("w", None) if arg.is_empty() => vec![Action::SwitchNow],
            ("x", None) if arg.is_empty() => vec![Action::CancelSwitch],
            ("q" | "quit" | "exit", None) => vec![Action::Quit],
            ("h" | "help", None) => {
                self.help = !self.help;
                vec![]
            }
            _ if head.len() >= 2 && arg.is_empty() => self.choose_name(&lower),
            _ => self.unknown(line),
        }
    }

    fn unknown(&mut self, line: &str) -> Vec<Action> {
        self.fail(format!("Unknown command \"{line}\"; ? for help."))
    }

    fn fail(&mut self, message: String) -> Vec<Action> {
        self.message = message;
        vec![]
    }

    /// The preset after the one in use, or before it.
    pub fn step_preset(&self, delta: i32) -> Vec<Action> {
        let kind = if delta < 0 { "preset.previous" } else { "preset.next" };
        vec![Action::Command(serde_json::json!({ "type": kind }))]
    }

    pub fn step_volume(&mut self, dir: i32) -> Vec<Action> {
        let next = if dir > 0 {
            self.settings.volume.saturating_add(VOLUME_STEP)
        } else {
            self.settings.volume.saturating_sub(VOLUME_STEP)
        };
        self.set_volume(next)
    }

    fn set_volume(&mut self, volume: u8) -> Vec<Action> {
        self.settings.volume = volume.min(100);
        self.message = format!("Volume {}.", self.settings.volume);
        vec![Action::Volume(self.settings.volume)]
    }

    fn remember(&mut self, engine: EngineKind, instrument: &str) {
        if engine == EngineKind::Ewi {
            if self.is_ewi_sound(instrument) {
                self.last_ewi_sound = Some(instrument.into());
                self.preset_overwrote_patch = true;
            }
            return;
        }
        // Engines that have the instrument go along, but for one that was left on a version of it.
        let family = self.family_of(engine, instrument);
        for e in EngineKind::ALL.into_iter().filter(|e| *e != EngineKind::Ewi) {
            let last = self.last(e).clone();
            if e == engine || (self.has(e, instrument) && self.family_of(e, &last) != family) {
                *self.last(e) = instrument.into();
            }
        }
    }

    fn switch_engine(&mut self, engine: EngineKind) -> Vec<Action> {
        let cur = self.settings.instrument.clone();
        match engine {
            EngineKind::Ewi => {
                if self.settings.engine == EngineKind::Synth && self.is_ewi_sound(&cur) {
                    // The same sound in both, to compare them.
                    self.select(EngineKind::Ewi, &cur)
                } else if let Some(sound) = self.last_ewi_sound.clone() {
                    self.select(EngineKind::Ewi, &sound)
                } else {
                    let keep = if self.is_ewi_sound(&cur) { self.last_spectral.clone() } else { cur };
                    let mut out = Vec::new();
                    if self.preset_overwrote_patch && self.programs.iter().any(|p| p.display == self.settings.program) {
                        out.push(Action::Program(self.settings.program));
                        self.preset_overwrote_patch = false;
                    }
                    out.extend(self.select(EngineKind::Ewi, &keep));
                    out
                }
            }
            engine => {
                // The version of this instrument that was played last there, else the instrument.
                let family = self.family_of(self.settings.engine, &cur);
                let last = self.last(engine).clone();
                let same = self.has(engine, &last) && self.family_of(engine, &last) == family;
                let named = [cur, family].into_iter().find(|id| self.has(engine, id));
                let target = named.filter(|_| !same).unwrap_or(last);
                self.select(engine, &target)
            }
        }
    }

    /// The other versions of the instrument one after the other: how they compare is for the player.
    fn next_version(&mut self) -> Vec<Action> {
        let (engine, id) = (self.settings.engine, self.settings.instrument.clone());
        let family = self.family_of(engine, &id);
        let versions: Vec<String> =
            self.sounds.iter().filter(|s| s.engine == engine && s.family() == family).map(|s| s.id.clone()).collect();
        let Some(at) = versions.iter().position(|v| *v == id).filter(|_| versions.len() > 1) else {
            return self.fail(format!("There is one version of {}.", self.selection_name()));
        };
        let next = (at + 1) % versions.len();
        let out = self.select(engine, &versions[next]);
        self.message = format!("Version {} of {}: {}.", next + 1, versions.len(), self.selection_name());
        out
    }

    fn select(&mut self, engine: EngineKind, instrument: &str) -> Vec<Action> {
        self.remember(engine, instrument);
        self.settings.engine = engine;
        self.settings.instrument = instrument.into();
        self.message = format!("Selected {}.", self.selection_name());
        let mut out = vec![Action::Select { engine, instrument: instrument.into() }];
        if self.settings.auto_audition {
            out.push(Action::Audition);
        }
        out
    }

    fn select_program(&mut self, display: u8) -> Vec<Action> {
        self.settings.program = display;
        self.last_ewi_sound = None;
        self.preset_overwrote_patch = false;
        let keep = if self.is_ewi_sound(&self.settings.instrument) {
            self.last_spectral.clone()
        } else {
            self.settings.instrument.clone()
        };
        let mut out = vec![Action::Program(display)];
        out.extend(self.select(EngineKind::Ewi, &keep));
        out
    }

    /// Everything of an engine as it is shown, with its number. Instruments are numbered first, so
    /// that another version of one does not move the numbers of those after it.
    fn numbered(&self, engine: EngineKind) -> Vec<(usize, &Listed)> {
        let mut all: Vec<(usize, &Listed)> = self.sounds.iter().filter(|s| s.engine == engine).enumerate().collect();
        all.sort_by_key(|(_, s)| s.family.is_some());
        let mut all: Vec<_> = all.into_iter().enumerate().map(|(i, (at, s))| (at, i + 1, s)).collect();
        all.sort_by_key(|(at, ..)| *at);
        all.into_iter().map(|(_, number, s)| (number, s)).collect()
    }

    fn numbered_as(&self, engine: EngineKind, number: usize) -> Option<String> {
        self.numbered(engine).into_iter().find(|(n, _)| *n == number).map(|(_, s)| s.id.clone())
    }

    /// The instruments listed for an engine, in order.
    fn ids(&self, engine: EngineKind) -> Vec<String> {
        self.sounds.iter().filter(|s| s.engine == engine).map(|s| s.id.clone()).collect()
    }

    fn name_of(&self, engine: EngineKind, id: &str) -> String {
        self.sound(engine, id).map_or(id, |s| &s.name).into()
    }

    fn choose_number(&mut self, n: i32) -> Vec<Action> {
        if self.settings.engine == EngineKind::Ewi {
            if n >= EWI_PRESET_BASE as i32 {
                let number = (n - EWI_PRESET_BASE as i32) as usize + 1;
                if let Some(id) = self.numbered_as(EngineKind::Ewi, number) {
                    return self.select(EngineKind::Ewi, &id);
                }
            }
            return match self.programs.iter().find(|p| p.display as i32 == n) {
                Some(p) => self.select_program(p.display),
                None => self.fail(format!("No program {n} in the bank.")),
            };
        }
        let engine = self.settings.engine;
        match usize::try_from(n).ok().and_then(|n| self.numbered_as(engine, n)) {
            Some(id) => self.select(engine, &id),
            None => self.fail(format!("No instrument {n}; there are {}.", self.ids(engine).len())),
        }
    }

    fn choose_name(&mut self, query: &str) -> Vec<Action> {
        if self.settings.engine == EngineKind::Ewi {
            let sounds = self.ids(EngineKind::Ewi);
            let named = |hit: &dyn Fn(&str, &str) -> bool| -> Vec<&str> {
                let hits = sounds.iter().filter(|id| hit(id, &self.name_of(EngineKind::Ewi, id).to_lowercase()));
                hits.map(String::as_str).collect()
            };
            let mut hits = named(&|id, _| id.starts_with(query));
            if hits.is_empty() && !query.starts_with("dw-") {
                let prog_hit = self.programs.iter().find(|p| p.name.to_lowercase().contains(query)).map(|p| p.display);
                if let Some(display) = prog_hit {
                    return self.select_program(display);
                }
                hits = named(&|id, name| {
                    id.strip_prefix("dw-").is_some_and(|s| s.starts_with(query)) || name.contains(query)
                });
            }
            if hits.contains(&query) {
                hits.retain(|h| *h == query);
            }
            match hits.as_slice() {
                [id] => return self.select(EngineKind::Ewi, id),
                [_, ..] => return self.fail(format!("\"{query}\" matches {}; type more.", hits.join(", "))),
                [] => {}
            }
            if query.starts_with("dw-") {
                if let Some(actions) = self.choose_cross_engine_dw(query) {
                    return actions;
                }
            }
            let hit = self.programs.iter().find(|p| p.name.to_lowercase().contains(query)).map(|p| p.display);
            return match hit {
                Some(display) => self.select_program(display),
                None => self.fail(format!("No program named like \"{query}\".")),
            };
        }
        let pool = self.ids(self.settings.engine);
        let mut hits: Vec<&str> = pool
            .iter()
            .map(String::as_str)
            .filter(|id| {
                id.starts_with(query) || self.name_of(self.settings.engine, id).to_lowercase().starts_with(query)
            })
            .collect();
        if hits.is_empty() {
            hits = pool
                .iter()
                .map(String::as_str)
                .filter(|id| id.strip_prefix("dw-").is_some_and(|s| s.starts_with(query)))
                .collect();
        }
        // "fl" means the flute, not also its other versions; the full id still reaches those.
        if hits.contains(&query) {
            hits.retain(|h| *h == query);
        } else {
            let all = hits.clone();
            hits.retain(|h| {
                let family = self.family_of(self.settings.engine, h);
                family == **h || !all.contains(&family.as_str())
            });
        }
        match hits.as_slice() {
            [id] => self.select(self.settings.engine, id),
            [] if query.starts_with("dw-") => self
                .choose_cross_engine_dw(query)
                .unwrap_or_else(|| self.fail(format!("No instrument named \"{query}\"."))),
            [] => self.fail(format!("No instrument named \"{query}\".")),
            _ => self.fail(format!("\"{query}\" matches {}; type more.", hits.join(", "))),
        }
    }

    fn choose_cross_engine_dw(&mut self, query: &str) -> Option<Vec<Action>> {
        let cross: Vec<(EngineKind, String)> = EngineKind::ALL
            .into_iter()
            .flat_map(|engine| self.sounds.iter().filter(move |s| s.engine == engine && s.id.starts_with(query)))
            // A version is meant only by its full name.
            .filter(|s| s.id == query || s.family.as_deref().is_none_or(|family| !family.starts_with(query)))
            .map(|s| (s.engine, s.id.clone()))
            .collect();
        if let Some((eng, id)) = cross.iter().find(|(_, id)| *id == query) {
            return Some(self.select(*eng, id));
        }
        match cross.as_slice() {
            [(eng, id)] => Some(self.select(*eng, id)),
            [_, ..] => {
                let names: Vec<&str> = cross.iter().map(|(_, id)| id.as_str()).collect();
                Some(self.fail(format!("\"{query}\" matches {}; type more.", names.join(", "))))
            }
            [] => None,
        }
    }

    fn step_item(&mut self, delta: i32) -> Vec<Action> {
        let items = self.items();
        let Some(current) = items.iter().position(|i| i.selected) else {
            return items.first().map_or(vec![], |i| self.choose_number(i.number as i32));
        };
        let next = (current as i32 + delta).clamp(0, items.len() as i32 - 1) as usize;
        if next == current {
            return vec![];
        }
        self.choose_number(items[next].number as i32)
    }

    fn step_engine(&mut self, delta: i32) -> Vec<Action> {
        let all = EngineKind::ALL;
        let i = all.iter().position(|&e| e == self.settings.engine).unwrap_or(0) as i32;
        let next = all[(i + delta).rem_euclid(all.len() as i32) as usize];
        self.switch_engine(next)
    }

    fn selection_name(&self) -> String {
        let s = &self.settings;
        match s.engine {
            EngineKind::Ewi => {
                if self.is_ewi_sound(&s.instrument) {
                    return format!("EWI synth {}", self.name_of(EngineKind::Ewi, &s.instrument));
                }
                match self.programs.iter().find(|p| p.display == s.program) {
                    Some(p) => format!("EWI program {} \"{}\"", p.display, p.name),
                    None => "EWI emulation".into(),
                }
            }
            engine => format!("{} {}", engine.name(), self.name_of(engine, &s.instrument)),
        }
    }

    fn items(&self) -> Vec<Item> {
        let s = &self.settings;
        match s.engine {
            EngineKind::Ewi => {
                let active_pre = self.is_ewi_sound(&s.instrument).then_some(s.instrument.as_str());
                let presets = self.numbered(EngineKind::Ewi).into_iter().map(|(number, sound)| Item {
                    number: EWI_PRESET_BASE - 1 + number as u16,
                    name: shown(sound),
                    selected: active_pre == Some(sound.id.as_str()),
                });
                let progs = self.programs.iter().map(|p| Item {
                    number: p.display as u16,
                    name: p.name.clone(),
                    selected: active_pre.is_none() && p.display == s.program,
                });
                presets.chain(progs).collect()
            }
            engine => {
                let id = s.instrument.as_str();
                let current = match engine {
                    _ if self.has(engine, id) => id,
                    EngineKind::Waveguide => &self.last_waveguide,
                    EngineKind::Hybrid => &self.last_hybrid,
                    EngineKind::Synth => &self.last_synth,
                    _ => &self.last_spectral,
                };
                self.numbered(engine)
                    .into_iter()
                    .map(|(number, sound)| Item {
                        number: number as u16,
                        name: shown(sound),
                        selected: sound.id == current,
                    })
                    .collect()
            }
        }
    }
}

fn short_engine_name(engine: EngineKind) -> &'static str {
    match engine {
        EngineKind::Ewi => "EWI",
        e => e.name(),
    }
}

/// A version stands indented under its instrument.
fn shown(sound: &Listed) -> String {
    format!("{}{}", if sound.family.is_some() { "  " } else { "" }, sound.name)
}

pub fn note_name(note: u8) -> String {
    const NAMES: [&str; 12] = ["C", "C#", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B"];
    format!("{}{}", NAMES[note as usize % 12], note as i32 / 12 - 1)
}

#[cfg(test)]
mod tests;
