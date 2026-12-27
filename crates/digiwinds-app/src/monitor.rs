//! What a controller sends and what becomes of it: one row per kind of message, with the raw
//! value, the range seen, what it is mapped to, and why it is ignored if it is.

use digiwinds_core::perform::Value;
use digiwinds_core::synth::{BendSource, BreathSource, ControllerConfig, GlideMode};
use serde::{Deserialize, Serialize};

/// Rows kept: a controller sends a handful, a broken one may send anything.
const MAX_ROWS: usize = 48;

/// A message as the stage got it, with the last value it was decoded to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Heard {
    pub msg: u32,
    pub value: Option<Value>,
}

/// Kinds in the order they are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Note,
    Velocity,
    Bend,
    Control(u8),
    Pressure,
    KeyPressure,
    Program,
    PedalBend,
    PedalLevel,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Row {
    /// What arrives, `CC 2 breath`.
    pub input: String,
    /// From 1; 0 if it comes from the routing.
    pub channel: u8,
    pub raw: i32,
    pub low: i32,
    pub high: i32,
    pub count: u64,
    /// The value the part gets, as text; empty if it gets none.
    pub mapped: String,
    pub used: bool,
    /// What it drives, or why it is ignored.
    pub route: String,
}

#[derive(Debug, Default)]
pub struct Monitor {
    /// Kind and channel of each row, in order.
    keys: Vec<(Kind, u8)>,
    rows: Vec<Row>,
    /// The last key pressed, while it is held.
    held: Option<u8>,
    /// The part was silenced and nothing arrived since: what was blown before no longer counts.
    silenced: bool,
}

/// Told to the monitor when the part is silenced.
pub(crate) const SILENCED: u32 = 0xff;

impl Monitor {
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn clear(&mut self) {
        *self = Self { held: self.held, silenced: self.silenced, ..Self::default() };
    }

    /// The last raw value of the breath the settings listen to.
    pub(crate) fn breath(&self, config: &ControllerConfig) -> Option<u8> {
        let last = self.last(breath_kind(config.breath_source)).map(|raw| raw as u8);
        last.map(|raw| if self.silenced { 0 } else { raw })
    }

    /// The last key pressed, while it is held.
    pub fn held(&self) -> Option<u8> {
        self.held
    }

    pub(crate) fn bend(&self) -> Option<i32> {
        self.last(Kind::Bend)
    }

    fn last(&self, kind: Kind) -> Option<i32> {
        self.keys.iter().position(|k| k.0 == kind).map(|at| self.rows[at].raw)
    }

    pub fn hear(&mut self, heard: Heard, config: &ControllerConfig) {
        let [status, d1, d2] = [heard.msg as u8, (heard.msg >> 8) as u8 & 0x7f, (heard.msg >> 16) as u8 & 0x7f];
        // The same from the controller: all sound off, all notes off.
        let hushed = status & 0xf0 == 0xb0 && matches!(d1, 120 | 123);
        self.silenced = heard.msg == SILENCED;
        if self.silenced || hushed {
            self.held = None;
        }
        let both = i32::from(d2) << 7 | i32::from(d1);
        let (kind, raw) = match status {
            0xf4 => (Kind::PedalBend, both - 8192),
            0xf5 => (Kind::PedalLevel, d1.into()),
            _ => match status & 0xf0 {
                0x90 if d2 > 0 => {
                    self.held = Some(d1);
                    (Kind::Note, d1.into())
                }
                // The note row keeps the last key.
                0x80 | 0x90 => {
                    self.held = self.held.filter(|key| *key != d1);
                    return;
                }
                0xa0 => (Kind::KeyPressure, d2.into()),
                0xb0 => (Kind::Control(d1), d2.into()),
                0xc0 => (Kind::Program, d1.into()),
                0xd0 => (Kind::Pressure, d1.into()),
                0xe0 => (Kind::Bend, both - 8192),
                _ => return,
            },
        };
        let channel = if status >= 0xf0 { 0 } else { (status & 0x0f) + 1 };
        self.note(kind, channel, raw, heard.value, config);
        if kind == Kind::Note {
            self.note(Kind::Velocity, channel, d2.into(), None, config);
        }
    }

    /// The control or program change heard last does something outside the sound.
    pub(crate) fn explain(&mut self, msg: u32, what: &str) {
        let kind = match msg as u8 & 0xf0 {
            0xb0 => Kind::Control((msg >> 8) as u8 & 0x7f),
            0xc0 => Kind::Program,
            _ => return,
        };
        if let Ok(at) = self.keys.binary_search(&(kind, (msg as u8 & 0x0f) + 1)) {
            (self.rows[at].used, self.rows[at].route) = (true, what.into());
        }
    }

    fn note(&mut self, kind: Kind, channel: u8, raw: i32, value: Option<Value>, config: &ControllerConfig) {
        let at = match self.keys.binary_search(&(kind, channel)) {
            Ok(at) => at,
            Err(_) if self.rows.len() >= MAX_ROWS => return,
            Err(at) => {
                let row = Row {
                    input: input_name(kind),
                    channel,
                    raw,
                    low: raw,
                    high: raw,
                    count: 0,
                    mapped: String::new(),
                    used: false,
                    route: String::new(),
                };
                self.keys.insert(at, (kind, channel));
                self.rows.insert(at, row);
                at
            }
        };
        let row = &mut self.rows[at];
        (row.raw, row.low, row.high, row.count) = (raw, row.low.min(raw), row.high.max(raw), row.count + 1);
        match route(kind, value, config) {
            Ok(target) => (row.used, row.route, row.mapped) = (true, target.into(), value.map_or("".into(), mapped)),
            Err(why) => (row.used, row.route, row.mapped) = (false, why, String::new()),
        }
    }
}

fn breath_kind(source: BreathSource) -> Kind {
    match source {
        BreathSource::Cc2 => Kind::Control(2),
        BreathSource::Cc11 => Kind::Control(11),
        BreathSource::Cc7 => Kind::Control(7),
        BreathSource::Aftertouch => Kind::Pressure,
    }
}

/// What the message drives, or why it drives nothing.
fn route(kind: Kind, value: Option<Value>, config: &ControllerConfig) -> Result<&'static str, String> {
    if kind == breath_kind(config.breath_source) {
        return Ok("breath");
    }
    let bends = |source| config.bend_enabled && config.bend_source == source;
    let unused = || Err("no sound uses it yet".into());
    match kind {
        Kind::Note => Ok("note"),
        Kind::Velocity => Err("kept in takes; no sound uses it yet".into()),
        Kind::Bend if !config.bend_enabled => Err("pitch bend is off".into()),
        Kind::Bend => Ok("bend"),
        Kind::Control(1) if bends(BendSource::PitchBendAndCc1) => Ok("bend"),
        Kind::Control(1) => unused(),
        Kind::Pressure if bends(BendSource::PitchBendAndAftertouch) => Ok("bend"),
        Kind::Pressure => unused(),
        Kind::Control(2 | 7 | 11) => Err(format!("breath comes from {}", config.breath_source.label())),
        Kind::Control(5) => match (config.glide_mode, value) {
            (GlideMode::Off, _) => Err("glide is off".into()),
            (_, Some(Value::Glide(s))) if s > 0.0 => Ok("glide"),
            (GlideMode::Cc65Gate, _) => Err("no glide: CC 65 is off, or this is at or below the threshold".into()),
            _ => Err("no glide: at or below the threshold".into()),
        },
        Kind::Control(65) if config.glide_mode == GlideMode::Cc65Gate => Ok("glide switch"),
        Kind::Control(65) => Err("the glide mode does not look at it".into()),
        Kind::Control(120 | 123) => Ok("all notes off"),
        Kind::Control(_) => Err("nothing is bound to it".into()),
        Kind::KeyPressure => Err("pressure of single keys is not read".into()),
        Kind::Program => Err("no preset is bound to it".into()),
        Kind::PedalBend => Ok("bend added by pedals"),
        Kind::PedalLevel => Ok("level"),
    }
}

fn input_name(kind: Kind) -> String {
    match kind {
        Kind::Note => "Note".into(),
        Kind::Velocity => "Velocity".into(),
        Kind::Bend => "Pitch bend".into(),
        Kind::Pressure => "Channel pressure".into(),
        Kind::KeyPressure => "Key pressure".into(),
        Kind::Program => "Program change".into(),
        Kind::PedalBend => "Pedal bend".into(),
        Kind::PedalLevel => "Pedal level".into(),
        Kind::Control(cc) => {
            let name = match cc {
                1 => " modulation",
                2 => " breath",
                5 => " glide time",
                7 => " volume",
                11 => " expression",
                65 => " glide switch",
                120 => " all sound off",
                123 => " all notes off",
                _ => "",
            };
            format!("CC {cc}{name}")
        }
    }
}

fn mapped(value: Value) -> String {
    const NAMES: [&str; 12] = ["C", "C#", "D", "Eb", "E", "F", "F#", "G", "G#", "A", "Bb", "B"];
    match value {
        Value::KeyDown { pitch, .. } => {
            let note = pitch.round() as usize;
            format!("{}{}", NAMES[note % 12], note as i32 / 12 - 1)
        }
        Value::Breath(b) => format!("{:.0} %", b * 100.0),
        Value::Bend(b) => format!("{:+.0} %", b * 100.0),
        Value::BendAdd(s) => format!("{s:+.2} semitones"),
        Value::Glide(s) => format!("{:.0} ms", s * 1000.0),
        Value::Expression { value, .. } => format!("{:.0} %", value * 100.0),
        Value::KeyUp { .. } | Value::BendRange(_) | Value::AllKeysUp => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use digiwinds_core::perform::MidiAdapter;
    use digiwinds_core::synth::ControllerProfile;

    /// The rows after `messages`, decoded as the stage does.
    fn rows(config: ControllerConfig, messages: &[[u8; 3]]) -> Vec<Row> {
        let (mut adapter, mut monitor) = (MidiAdapter::default(), Monitor::default());
        adapter.set_config(config, |_| {});
        for &[status, d1, d2] in messages {
            let mut value = None;
            adapter.decode(status, d1, d2, |v| value = Some(v));
            let msg = u32::from(status) | u32::from(d1) << 8 | u32::from(d2) << 16;
            monitor.hear(Heard { msg, value }, &config);
        }
        monitor.rows
    }

    #[test]
    fn an_aerophone_is_explained() {
        let config = ControllerProfile::Aerophone.default_config();
        let messages = [
            [0xb0, 11, 87],
            [0xb0, 2, 12],
            [0xb0, 2, 54],
            [0x90, 69, 40],
            [0x80, 69, 0],
            [0xe0, 0, 0x60],
            [0xb0, 1, 127],
            [0xb0, 65, 90],
            [0xb0, 80, 127],
        ];
        let rows = rows(config, &messages);
        let shown: Vec<_> = rows.iter().map(|r| (r.input.as_str(), r.mapped.as_str(), r.used)).collect();
        assert_eq!(
            shown,
            [
                ("Note", "A4", true),
                ("Velocity", "", false),
                ("Pitch bend", "+49 %", true),
                ("CC 1 modulation", "", false),
                ("CC 2 breath", "43 %", true),
                ("CC 11 expression", "", false),
                ("CC 65 glide switch", "", false),
                ("CC 80", "", false),
            ]
        );
        let breath = &rows[4];
        assert_eq!((breath.raw, breath.low, breath.high, breath.count, breath.channel), (54, 12, 54, 2, 1));
        assert_eq!(rows[5].route, "breath comes from CC 2 (breath)");
    }

    #[test]
    fn glide_says_why_it_does_nothing() {
        let config = ControllerProfile::EwiUsb.default_config();
        let glide = |messages: &[[u8; 3]]| {
            let rows = rows(config, messages);
            let row = rows.into_iter().find(|r| r.input.starts_with("CC 5 ")).unwrap();
            (row.used, row.mapped)
        };
        assert_eq!(glide(&[[0xb0, 5, 64]]), (false, String::new()));
        assert!(glide(&[[0xb0, 65, 127], [0xb0, 5, 64]]).0);
    }

    #[test]
    fn a_silenced_part_holds_nothing() {
        let config = ControllerConfig::default();
        let mut monitor = Monitor::default();
        let mut hear = |msg: u32| {
            monitor.hear(Heard { msg, value: None }, &config);
            (monitor.held(), monitor.breath(&config), monitor.rows().len())
        };
        hear(0xb0 | 2 << 8 | 90 << 16);
        assert_eq!(hear(0x90 | 60 << 8 | 90 << 16), (Some(60), Some(90), 3));
        assert_eq!(hear(SILENCED), (None, Some(0), 3));
        assert_eq!(hear(0xb0 | 2 << 8 | 70 << 16), (None, Some(70), 3));
    }

    #[test]
    fn a_flood_of_kinds_is_bounded() {
        let all: Vec<[u8; 3]> = (0..16).flat_map(|c| (0..120).map(move |cc| [0xb0 | c, cc, 1])).collect();
        assert_eq!(rows(ControllerConfig::default(), &all).len(), MAX_ROWS);
    }
}
