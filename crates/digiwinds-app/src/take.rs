//! Takes, version 1: what the controller sent and what the instrument was asked to play.
//!
//! A take is a JSON-lines file, one record per line, the first being the header. Raw records keep
//! the source's messages with times in microseconds; event records keep the values the part
//! received, at the frame each took effect. Frames count from the start of the take at the
//! header's sample rate.

use std::io::{BufRead, Write};

use digiwinds_core::perform::{Axis, Temperament, Tuning, Value};
use digiwinds_core::smf::TimedEvent;
use digiwinds_core::synth::{
    BendSource, BreathSource, ControllerConfig, ControllerProfile, FxMode, FxParams, GlideMode,
};
use serde::{Deserialize, Serialize};

pub const FORMAT: &str = "digiwinds-take";
pub const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Header {
    pub format: String,
    pub version: u32,
    /// Rate of the frame numbers; 0 when the take holds raw input only.
    pub sample_rate: u32,
    /// Resolution of the raw times. Imported MIDI files have 1000.
    pub precision_us: u32,
    /// Where the take came from: `live`, `smf`, `script`.
    pub source: String,
    /// The take began from a fresh voice and part, so it re-renders exactly.
    pub exact_start: bool,
}

impl Header {
    pub fn new(sample_rate: u32, precision_us: u32, source: &str, exact_start: bool) -> Self {
        Self { format: FORMAT.into(), version: VERSION, sample_rate, precision_us, source: source.into(), exact_start }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "r", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Record {
    /// The sound from this frame on. User sounds travel with the take; factory sounds are
    /// named, with their content hash.
    Sound {
        frame: u64,
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hash: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        document: Option<serde_json::Value>,
        /// The sound's own bend range in force.
        bend_range: f32,
    },
    /// Calibration and bindings applied to the raw input from here on.
    Controller {
        frame: u64,
        #[serde(with = "ControllerDef")]
        config: ControllerConfig,
    },
    Fx {
        frame: u64,
        #[serde(with = "FxDef")]
        fx: FxParams,
        octave: bool,
    },
    /// Reference pitch and temperament from here on; 440 Hz and equal before the first.
    Tuning {
        frame: u64,
        #[serde(with = "TuningDef")]
        tuning: Tuning,
    },
    /// One source message, `t` microseconds after the start of the take.
    Raw {
        t: u64,
        m: [u8; 3],
        /// When it reached the program, if that differs from `t`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        arrival: Option<u64>,
    },
    Event {
        frame: u64,
        ord: u32,
        #[serde(with = "ValueDef")]
        value: Value,
    },
    /// All sound off.
    Panic {
        frame: u64,
    },
    /// Something is missing here; the take does not re-render faithfully past it.
    Gap {
        frame: u64,
        reason: String,
    },
    End {
        frame: u64,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Take {
    pub header: Header,
    pub records: Vec<Record>,
}

impl Take {
    pub fn new(header: Header) -> Self {
        Self { header, records: Vec::new() }
    }

    pub fn gaps(&self) -> usize {
        self.records.iter().filter(|r| matches!(r, Record::Gap { .. })).count()
    }

    pub fn write(&self, mut out: impl Write) -> std::io::Result<()> {
        serde_json::to_writer(&mut out, &self.header)?;
        out.write_all(b"\n")?;
        for record in &self.records {
            serde_json::to_writer(&mut out, record)?;
            out.write_all(b"\n")?;
        }
        out.flush()
    }

    pub fn read(input: impl BufRead) -> Result<Self, String> {
        let mut lines = input.lines().enumerate();
        let (_, first) = lines.next().ok_or("empty take")?;
        let first = first.map_err(|e| e.to_string())?;
        let header: Header = serde_json::from_str(&first).map_err(|e| format!("line 1: {e}"))?;
        if header.format != FORMAT || header.version != VERSION {
            return Err(format!("not a version {VERSION} take"));
        }
        let mut take = Self::new(header);
        for (number, line) in lines {
            let line = line.map_err(|e| e.to_string())?;
            if line.trim().is_empty() {
                continue;
            }
            take.records.push(serde_json::from_str(&line).map_err(|e| format!("line {}: {e}", number + 1))?);
        }
        Ok(take)
    }

    /// A raw-input take from timed messages. Times are rounded to `precision_us`.
    pub fn from_raw(messages: impl IntoIterator<Item = (u64, [u8; 3])>, precision_us: u32, source: &str) -> Self {
        let mut take = Self::new(Header::new(0, precision_us, source, true));
        take.records.extend(messages.into_iter().map(|(t, m)| Record::Raw { t, m, arrival: None }));
        take
    }

    /// Imports the channel messages of a MIDI file.
    pub fn from_smf(bytes: &[u8]) -> Result<Self, String> {
        let events = digiwinds_core::smf::read_smf(bytes)?;
        let raw = events.iter().map(|e| ((e.seconds * 1e6).round() as u64, [e.status, e.d1, e.d2]));
        Ok(Self::from_raw(raw, 1000, "smf"))
    }

    /// The raw input as MIDI file events, for interchange.
    pub fn to_smf(&self) -> Vec<u8> {
        let events: Vec<TimedEvent> = self
            .records
            .iter()
            .filter_map(|r| match r {
                // The router's own messages are not MIDI.
                Record::Raw { t, m, .. } if m[0] < 0xf0 => {
                    Some(TimedEvent { seconds: *t as f64 / 1e6, status: m[0], d1: m[1], d2: m[2] })
                }
                _ => None,
            })
            .collect();
        digiwinds_core::smf::write_smf(&events)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Value", tag = "k", content = "v", rename_all = "camelCase")]
enum ValueDef {
    KeyDown {
        key: u16,
        pitch: f32,
        velocity: Option<f32>,
    },
    KeyUp {
        key: u16,
    },
    Breath(f32),
    Bend(f32),
    Glide(f32),
    Expression {
        #[serde(with = "AxisDef")]
        axis: Axis,
        value: f32,
    },
    BendRange(Option<f32>),
    BendAdd(f32),
    AllKeysUp,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Axis", rename_all = "camelCase")]
enum AxisDef {
    Modulation,
    Pressure,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "ControllerConfig", rename_all = "camelCase")]
struct ControllerDef {
    #[serde(with = "ProfileDef")]
    profile: ControllerProfile,
    #[serde(with = "BreathDef")]
    breath_source: BreathSource,
    breath_floor: u8,
    #[serde(default = "full_breath")]
    breath_max: u8,
    #[serde(default)]
    breath_curve: i8,
    breath_gain: u8,
    #[serde(with = "GlideDef")]
    glide_mode: GlideMode,
    glide_threshold: u8,
    glide_scale: u8,
    bend_enabled: bool,
    #[serde(with = "BendDef")]
    bend_source: BendSource,
    bend_range_override: u8,
    bend_deadzone: u8,
    #[serde(default = "full_bend")]
    bend_full: u8,
    #[serde(default)]
    bend_curve: i8,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Tuning")]
struct TuningDef {
    a4: u16,
    #[serde(with = "temperament")]
    temperament: Temperament,
    #[serde(default)]
    root: u8,
}

mod temperament {
    use super::{Deserialize, Temperament};

    pub fn serialize<S: serde::Serializer>(t: &Temperament, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(t.id())
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Temperament, D::Error> {
        let id = String::deserialize(from)?;
        Temperament::from_id(&id).ok_or_else(|| serde::de::Error::custom(format!("no temperament {id}")))
    }
}

pub fn tuning_to_value(tuning: &Tuning) -> serde_json::Value {
    TuningDef::serialize(tuning, serde_json::value::Serializer).unwrap_or_default()
}

pub fn tuning_from_value(value: serde_json::Value) -> Result<Tuning, String> {
    TuningDef::deserialize(value).map(Tuning::clamped).map_err(|e| e.to_string())
}

// Takes from before these settings played with these values.
fn full_breath() -> u8 {
    127
}

fn full_bend() -> u8 {
    100
}

/// The controller settings as takes, saved setups and clients write them.
pub fn controller_to_value(config: &ControllerConfig) -> serde_json::Value {
    ControllerDef::serialize(config, serde_json::value::Serializer).unwrap_or_default()
}

pub fn fx_to_value(fx: &FxParams) -> serde_json::Value {
    FxDef::serialize(fx, serde_json::value::Serializer).unwrap_or_default()
}

pub fn fx_from_value(value: serde_json::Value) -> Result<FxParams, String> {
    FxDef::deserialize(value).map_err(|e| e.to_string())
}

pub fn controller_from_value(value: serde_json::Value) -> Result<ControllerConfig, String> {
    ControllerDef::deserialize(value).map_err(|e| e.to_string())
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "ControllerProfile", rename_all = "camelCase")]
enum ProfileDef {
    Ewi4000s,
    Ewi5000,
    EwiUsb,
    Aerophone,
    GenericWind,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "BreathSource", rename_all = "camelCase")]
enum BreathDef {
    Cc2,
    Cc11,
    Cc7,
    Aftertouch,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "GlideMode", rename_all = "camelCase")]
enum GlideDef {
    Off,
    AutoCc5,
    Cc65Gate,
    Always,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "BendSource", rename_all = "camelCase")]
enum BendDef {
    PitchBend,
    PitchBendAndCc1,
    PitchBendAndAftertouch,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "FxMode", rename_all = "camelCase")]
enum FxModeDef {
    Default,
    Dry,
    Custom,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "FxParams", rename_all = "camelCase")]
struct FxDef {
    #[serde(with = "FxModeDef")]
    mode: FxMode,
    chorus_on: bool,
    chorus_rate: u8,
    chorus_depth: u8,
    chorus_wet: u8,
    chorus_feedback: u8,
    delay_level: u8,
    delay_time: u8,
    delay_feedback: u8,
    delay_damp: u8,
    reverb_level: u8,
    reverb_time: u8,
    reverb_damp: u8,
    reverb_density: u8,
    delay_ping_pong: u8,
    room_mix: u8,
    drive: u8,
    tone: i8,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_record_round_trips() {
        let mut take = Take::new(Header::new(48_000, 1, "live", true));
        take.records = vec![
            Record::Sound { frame: 0, id: "flute".into(), hash: Some("ab".into()), document: None, bend_range: 2.0 },
            Record::Controller { frame: 0, config: ControllerProfile::Aerophone.default_config() },
            Record::Fx { frame: 0, fx: FxParams { tone: -3, ..FxParams::default() }, octave: true },
            Record::Raw { t: 12, m: [0x90, 60, 100], arrival: Some(15) },
            Record::Event { frame: 16, ord: 0, value: Value::Breath(0.1) },
            Record::Event { frame: 16, ord: 1, value: Value::KeyDown { key: 60, pitch: 60.0, velocity: None } },
            Record::Event { frame: 32, ord: 0, value: Value::Expression { axis: Axis::Pressure, value: 0.5 } },
            Record::Event { frame: 32, ord: 1, value: Value::BendRange(None) },
            Record::Event { frame: 48, ord: 0, value: Value::AllKeysUp },
            Record::Panic { frame: 50 },
            Record::Gap { frame: 60, reason: "storage".into() },
            Record::End { frame: 64 },
        ];
        let mut bytes = Vec::new();
        take.write(&mut bytes).unwrap();
        assert_eq!(Take::read(&bytes[..]).unwrap(), take);
    }

    #[test]
    fn a_midi_file_imports_with_its_precision() {
        let midi = digiwinds_core::smf::write_smf(&[TimedEvent { seconds: 0.0015, status: 0xb0, d1: 2, d2: 9 }]);
        let take = Take::from_smf(&midi).unwrap();
        assert_eq!(take.header.precision_us, 1000);
        assert_eq!(take.records, [Record::Raw { t: 2000, m: [0xb0, 2, 9], arrival: None }]);
        assert_eq!(take.to_smf(), midi);
    }
}
