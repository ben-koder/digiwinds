//! The keyboard console in the page, as one more client: it follows the state signals and turns
//! keys and taps into protocol commands. Its screen is handed to the page as runs of cells.

use digiwinds_app::session::DRAFT;
use digiwinds_app::take::{
    controller_from_value, controller_to_value, fx_from_value, fx_to_value, tuning_from_value, tuning_to_value,
};
use digiwinds_console::{Action, Console, Key, Listed, Mouse, MouseKind, Program, Settings, Status};
use digiwinds_core::EngineKind;
use ratatui::backend::TestBackend;
use ratatui::style::{Color, Modifier};
use ratatui::Terminal as Screen;
use serde_json::{json, Map, Value};

pub struct Terminal {
    console: Console,
    screen: Screen<TestBackend>,
    signals: Map<String, Value>,
    /// The part shown, from 1, and how many there are.
    part: usize,
    parts: usize,
}

impl Default for Terminal {
    fn default() -> Self {
        let settings = Settings { instrument: "dw-lyric-reed".into(), ..Settings::default() };
        let Ok(screen) = Screen::new(TestBackend::new(80, 24));
        let mut console = Console::new(settings, Vec::new());
        console.devices_elsewhere("The devices are chosen on the Setup page.");
        Self { console, screen, signals: Map::new(), part: 1, parts: 1 }
    }
}

impl Terminal {
    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.screen.backend_mut().resize(cols.clamp(20, 300), rows.clamp(8, 100));
    }

    /// Takes in a `state` message and shows what the instrument holds.
    pub fn state(&mut self, text: &str) {
        let Ok(mut msg) = serde_json::from_str::<Value>(text) else { return };
        if let Some(notice) = msg["notice"].as_str() {
            self.console.log(notice);
        }
        let Value::Object(signals) = msg["signals"].take() else { return };
        // Follow only news of the part: meters come all the time, and what is held here may be
        // older than a choice just made at this console.
        let news = |name: &str| signals.contains_key(&format!("part{}.{name}", self.part));
        let (presets, preset) = (signals.contains_key("presets"), news("preset"));
        let (setup, sound) = (news("controller") || news("effects"), news("sound") || news("settings"));
        // The library is told once, when an instrument is connected: it may have fewer parts.
        let fresh = signals.contains_key("library");
        if fresh {
            self.signals.clear();
            self.part = 1;
        }
        self.signals.extend(signals);
        let parts = if self.signals.get("part2.sound").is_some_and(|s| !s.is_null()) { 2 } else { 1 };
        // The part shown may be the one that was taken away.
        let moved = self.part > parts;
        self.part = self.part.min(parts);
        if fresh || parts != self.parts {
            self.parts = parts;
            self.console.set_parts(self.part, parts);
        }
        if setup || moved {
            self.follow_setup();
        }
        if sound || moved {
            self.follow_sound();
        }
        if fresh || presets {
            self.console.set_presets(self.signals.get("presets").unwrap_or(&Value::Null));
        }
        if preset || moved {
            self.follow_preset();
        }
    }

    /// A signal of the part shown.
    fn signal(&self, name: &str) -> &Value {
        self.signals.get(&format!("part{}.{name}", self.part)).unwrap_or(&Value::Null)
    }

    fn follow_setup(&mut self) {
        if let Ok(config) = controller_from_value(self.signal("controller")["settings"].clone()) {
            self.console.set_controller(config);
        }
        if let Ok(fx) = fx_from_value(self.signal("effects").clone()) {
            self.console.set_fx(fx);
        }
    }

    fn follow_preset(&mut self) {
        let view = self.signal("preset").clone();
        self.console.set_preset(&view);
    }

    /// What the instrument's library offers, which may not be what this page was built with.
    fn sounds(&self) -> Vec<Listed> {
        let library = self.signals.get("library").and_then(Value::as_array);
        let entries = library.into_iter().flatten().filter(|e| e["program"] != true);
        let text = |v: &Value| v.as_str().map(String::from);
        entries
            .filter_map(|e| {
                Some(Listed {
                    engine: EngineKind::from_id(e["engine"].as_str()?)?,
                    id: text(&e["model"])?,
                    name: text(&e["title"]).or_else(|| text(&e["name"]))?,
                    family: text(&e["family"]).filter(|_| e["version"] == true),
                })
            })
            .collect()
    }

    /// The programs of the bank a `dw-sound` has loaded.
    fn programs(&self) -> Vec<Program> {
        let library = self.signals.get("library").and_then(Value::as_array);
        let entries = library.into_iter().flatten().filter(|e| e["program"] == true);
        entries
            .filter_map(|e| {
                let display = e["model"].as_str()?.strip_prefix("program-")?.parse().ok()?;
                Some(Program { display, name: e["title"].as_str()?.into() })
            })
            .collect()
    }

    fn follow_sound(&mut self) {
        let (sound, settings) = (self.signal("sound").clone(), self.signal("settings").clone());
        let (Some(engine), Some(instrument)) =
            (sound["engine"].as_str().and_then(EngineKind::from_id), sound["model"].as_str())
        else {
            return;
        };
        if let Ok(tuning) = tuning_from_value(settings["tuning"].clone()) {
            self.console.set_tuning(tuning);
        }
        let number = |v: &Value| v.as_u64().unwrap_or(0).min(100) as u8;
        // A draft is not in the library.
        let mut sounds = self.sounds();
        sounds.extend((instrument == DRAFT).then(|| Listed {
            engine,
            id: DRAFT.into(),
            name: sound["title"].as_str().unwrap_or("Draft").into(),
            family: None,
        }));
        self.console.set_sounds(sounds);
        self.console.set_programs(self.programs());
        self.console.follow(&Settings {
            engine,
            instrument: instrument.into(),
            program: number(&sound["program"]),
            volume: number(&settings["volume"]),
            floor: number(&settings["breathFloor"]),
            auto_audition: settings["autoAudition"].as_bool().unwrap_or(true),
        });
        self.console.set_pending(sound["pending"] == true);
        self.console.set_recording(settings["recording"] == true);
    }

    /// A key, named as the browser names it (`KeyboardEvent.key`).
    pub fn key(&mut self, name: &str, ctrl: bool) -> Vec<Value> {
        let mut chars = name.chars();
        let key = match name {
            // Written so by the page: Alt and a digit.
            alt if alt.starts_with("Alt+") => match alt[4..].parse() {
                Ok(digit @ 0..=9) => Key::Preset(digit),
                _ => return Vec::new(),
            },
            "Enter" => Key::Enter,
            "Backspace" => Key::Backspace,
            "Escape" => Key::Esc,
            "ArrowUp" => Key::Up,
            "ArrowDown" => Key::Down,
            "ArrowLeft" => Key::Left,
            "ArrowRight" => Key::Right,
            "Tab" => Key::Tab,
            "PageUp" => Key::PageUp,
            "PageDown" => Key::PageDown,
            f if f.starts_with('F') && f.len() > 1 => match f[1..].parse() {
                Ok(n) => Key::F(n),
                Err(_) => return Vec::new(),
            },
            _ => match (chars.next(), chars.next()) {
                (Some(_), None) if ctrl => return Vec::new(),
                (Some(c), None) => Key::Char(c),
                _ => return Vec::new(),
            },
        };
        let actions = self.console.key(key);
        self.commands(actions)
    }

    /// A press or drag at a cell, or a wheel step (`press`, `drag`, `up`, `down`).
    pub fn pointer(&mut self, kind: &str, col: u16, row: u16) -> Vec<Value> {
        let kind = match kind {
            "press" => MouseKind::Press,
            "drag" => MouseKind::Drag,
            "up" => MouseKind::ScrollUp,
            "down" => MouseKind::ScrollDown,
            _ => return Vec::new(),
        };
        let actions = self.console.mouse(Mouse { kind, col, row });
        self.commands(actions)
    }

    fn commands(&mut self, actions: Vec<Action>) -> Vec<Value> {
        let mut out = Vec::new();
        for action in actions {
            let mut command = match action {
                Action::Select { engine, instrument } => {
                    json!({ "type": "instrument", "engine": engine.id(), "model": instrument })
                }
                Action::Program(value) => json!({ "type": "program", "value": value }),
                Action::Volume(value) => json!({ "type": "volume", "value": value }),
                Action::BreathFloor(value) => json!({ "type": "breathFloor", "value": value }),
                Action::Panic => json!({ "type": "reset" }),
                Action::Audition => json!({ "type": "audition" }),
                Action::SwitchAtRest(on) => json!({ "type": "switchAtRest", "on": on }),
                Action::AutoAudition(on) => json!({ "type": "autoAudition", "on": on }),
                Action::SwitchNow => json!({ "type": "switchNow" }),
                Action::CancelSwitch => json!({ "type": "cancelSwitch" }),
                Action::Fx(fx) => json!({ "type": "effects.set", "values": fx_to_value(&fx) }),
                Action::Controller(config) => {
                    json!({ "type": "controller.set", "values": controller_to_value(&config) })
                }
                Action::Tuning(tuning) => json!({ "type": "tuning.set", "values": tuning_to_value(&tuning) }),
                Action::Calibrate => json!({ "type": "controller.calibrate" }),
                Action::CancelCalibration => json!({ "type": "controller.cancel" }),
                Action::ClearMonitor => json!({ "type": "monitor.clear" }),
                Action::Record => json!({ "type": "record", "on": self.signal("settings")["recording"] != true }),
                Action::PlayTake if self.signal("settings")["playing"].is_string() => json!({ "type": "take.stop" }),
                Action::PlayTake => json!({ "type": "take.play" }),
                Action::Part(part) => {
                    self.part = part;
                    self.console.set_parts(part, self.parts);
                    self.follow_setup();
                    self.follow_sound();
                    self.follow_preset();
                    continue;
                }
                Action::Command(message) => message,
                Action::Quit => continue,
                _ => {
                    self.console.log("That is not available in the browser yet.");
                    continue;
                }
            };
            command["part"] = self.part.into();
            out.push(command);
        }
        out
    }

    /// Draws, and returns `{cols, rows, lines}`: each line is runs of `[text, fg, bg, style]`.
    /// A colour is `""` (default), `"0"`–`"15"` (ANSI) or `"#rrggbb"`; style bits are bold 1,
    /// dim 2, reversed 4.
    pub fn frame(&mut self) -> Value {
        let meters = self.signals.get("meters").cloned().unwrap_or_default();
        // The names are those of `dw-sound`'s meters; the page's own lack most of them.
        let number = |name: &str| meters[name].as_u64().unwrap_or(0);
        let ms = |name: &str| meters[name].as_f64().unwrap_or(0.0) as f32;
        let text = |name: &str, otherwise: &str| meters[name].as_str().unwrap_or(otherwise).to_string();
        let input = self.signal("input");
        let status = Status {
            inputs: serde_json::from_value(self.signal("monitor").clone()).unwrap_or_default(),
            calibration: self.signal("controller")["calibration"].as_str().map(String::from),
            sample_rate: number("sampleRate") as u32,
            frames: number("callbackFrames") as u32,
            output_latency_ms: ms("outputLatencyMs"),
            load_percent: ms("peakLoadPercent"),
            breath: input["breath"].as_u64().unwrap_or(0).min(127) as u8,
            note: input["note"].as_u64().map(|n| n.min(127) as u8),
            midi_port: text("midiPort", "browser"),
            midi_events: number("midiEvents"),
            dropped: number("dropped"),
            restarts: number("restarts") as u32,
            xruns: number("xruns"),
            audio_host: text("audioApi", "Web Audio"),
            audio_device: text("device", ""),
            midi_delay_ms: ms("midiDelayMs"),
            midi_late: number("midiLate"),
            midi_delay_auto: meters["midiDelayAuto"] == true,
            ..Status::default()
        };
        let console = &mut self.console;
        let Ok(drawn) = self.screen.draw(|frame| console.render(frame, &status));
        let width = drawn.area.width as usize;
        let lines: Vec<Value> = drawn
            .buffer
            .content
            .chunks(width.max(1))
            .map(|row| {
                let mut runs: Vec<(String, String, String, u8)> = Vec::new();
                for cell in row {
                    let mut style = 0;
                    for (bit, modifier) in [(1, Modifier::BOLD), (2, Modifier::DIM), (4, Modifier::REVERSED)] {
                        style |= if cell.modifier.contains(modifier) { bit } else { 0 };
                    }
                    let (fg, bg) = (colour(cell.fg), colour(cell.bg));
                    match runs.last_mut() {
                        Some(run) if run.1 == fg && run.2 == bg && run.3 == style => run.0.push_str(cell.symbol()),
                        _ => runs.push((cell.symbol().to_string(), fg, bg, style)),
                    }
                }
                json!(runs)
            })
            .collect();
        json!({ "cols": width, "rows": lines.len(), "lines": lines })
    }
}

fn colour(colour: Color) -> String {
    let ansi = [
        Color::Black,
        Color::Red,
        Color::Green,
        Color::Yellow,
        Color::Blue,
        Color::Magenta,
        Color::Cyan,
        Color::Gray,
        Color::DarkGray,
        Color::LightRed,
        Color::LightGreen,
        Color::LightYellow,
        Color::LightBlue,
        Color::LightMagenta,
        Color::LightCyan,
        Color::White,
    ];
    match colour {
        Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
        Color::Indexed(n) if n < 16 => n.to_string(),
        other => ansi.iter().position(|&c| c == other).map_or_else(String::new, |i| i.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrument::Instrument;

    fn text(frame: &Value) -> String {
        let lines = frame["lines"].as_array().unwrap();
        lines.iter().flat_map(|l| l.as_array().unwrap().iter().map(|r| r[0].as_str().unwrap()).chain(["\n"])).collect()
    }

    #[test]
    fn typing_in_the_terminal_changes_the_instrument_and_the_screen_follows() {
        let mut instrument = Instrument::new(48_000.0);
        let mut terminal = Terminal::default();
        terminal.resize(120, 40);
        terminal.state(&instrument.state().unwrap().to_string());
        let mut commands = Vec::new();
        // Spectral engine, then the flute by name.
        for key in ["e", " ", "2", "Enter", "f", "l", "u", "t", "e", "Enter"] {
            commands.extend(terminal.key(key, false));
        }
        for command in commands {
            let reply = instrument.command(&command.to_string());
            assert_eq!(reply["type"], "ack", "{command}: {reply}");
            instrument.render(128);
        }
        let state = instrument.state().unwrap();
        assert_eq!(state["signals"]["part1.sound"]["instrument"], "flute");
        terminal.state(&state.to_string());
        let frame = terminal.frame();
        assert_eq!((frame["cols"].as_u64(), frame["rows"].as_u64()), (Some(120), Some(40)));
        assert!(text(&frame).contains("Flute"), "{}", text(&frame));
    }

    #[test]
    fn programs_of_a_loaded_bank_are_named() {
        let mut terminal = Terminal::default();
        terminal.resize(120, 40);
        let library = json!([{ "engine": "ewi", "model": "program-07", "title": "Singing Saw", "program": true }]);
        let sound = json!({ "engine": "ewi", "model": "program-07", "title": "Singing Saw", "program": 7 });
        let signals = json!({ "library": library, "part1.sound": sound, "part1.settings": { "volume": 80 } });
        terminal.state(&json!({ "type": "state", "signals": signals }).to_string());
        assert!(text(&terminal.frame()).contains("EWI program 7 \"Singing Saw\""), "{}", text(&terminal.frame()));
    }

    #[test]
    fn the_terminal_shows_and_changes_the_part_it_chose() {
        let sound = |model: &str| json!({ "engine": "spectral", "model": model, "name": model });
        let mut terminal = Terminal::default();
        terminal.resize(120, 40);
        assert!(terminal.key("p", false).is_empty());
        terminal.key("Backspace", false);
        let entry = |model: &str, name: &str| json!({ "engine": "spectral", "model": model, "name": name });
        let library = [entry("flute", "Flute"), entry("oboe", "Oboe"), entry("clarinet", "Clarinet")];
        let signals = json!({ "library": library, "part1.sound": sound("flute"), "part2.sound": sound("oboe"),
            "part1.settings": { "volume": 80 }, "part2.settings": { "volume": 35 },
            "part2.input": { "breath": 77, "note": 60 } });
        terminal.state(&json!({ "type": "state", "signals": signals }).to_string());
        assert!(text(&terminal.frame()).contains("Part 1 of 2"));
        terminal.key("p", false);
        assert!(terminal.key("Enter", false).is_empty(), "a choice of this screen alone");
        let shown = text(&terminal.frame());
        for expected in ["Part 2 of 2", "Spectral Oboe", "Volume  35", "Breath  77", "Note C4"] {
            assert!(shown.contains(expected), "{expected}: {shown}");
        }
        let commands = terminal.key("+", false);
        assert_eq!((&commands[0]["type"], &commands[0]["part"]), (&json!("volume"), &json!(2)));
        // News of the other part changes nothing here.
        terminal.state(&json!({ "signals": { "part1.sound": sound("clarinet") } }).to_string());
        assert!(text(&terminal.frame()).contains("Spectral Oboe"));
    }

    #[test]
    fn controller_and_effects_can_be_set_from_the_terminal() {
        let mut instrument = Instrument::new(48_000.0);
        let mut terminal = Terminal::default();
        terminal.resize(100, 40);
        terminal.state(&instrument.state().unwrap().to_string());
        let mut press = |instrument: &mut Instrument, key: &str| {
            for command in terminal.key(key, false) {
                let reply = instrument.command(&command.to_string());
                assert_eq!(reply["type"], "ack", "{command}: {reply}");
            }
            instrument.command(&json!({ "type": "midi", "data": [0xb0, 2, 90] }).to_string());
            instrument.render(128);
            let state = instrument.state().unwrap();
            terminal.state(&state.to_string());
            (state, text(&terminal.frame()))
        };
        press(&mut instrument, "F5");
        let (_, shown) = press(&mut instrument, "c");
        assert!(shown.contains("CALIBRATING 1/2") && shown.contains("CC 2 breath"), "{shown}");
        press(&mut instrument, "x");
        press(&mut instrument, "ArrowDown");
        let (state, _) = press(&mut instrument, "ArrowLeft");
        assert_eq!(state["signals"]["part1.controller"]["settings"]["glideMode"], "off");
        let (state, _) = press(&mut instrument, "Alt+3");
        let (_, shown) = press(&mut instrument, "F3");
        assert_eq!(state["signals"]["part1.sound"]["title"], "Flute");
        assert!(shown.contains("as in \"Concert flute\""), "{shown}");
        let (state, shown) = press(&mut instrument, "c");
        assert_eq!(state["signals"]["presets"]["presets"][8]["name"], "Flute");
        assert!(shown.contains("Flute (Spectral)"), "{shown}");
        press(&mut instrument, "F2");
        let (state, _) = press(&mut instrument, "ArrowRight");
        assert_eq!(state["signals"]["part1.effects"]["mode"], "default", "from the preset's own rack");
    }
}
