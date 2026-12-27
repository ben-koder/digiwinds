//! Presets: what matters while playing (sound, effects, glide, …) under one button, key or MIDI
//! message. Each setting of a preset has a value or is `"*"`: left as it is when the preset is used.
//! So one preset can change everything, and another only the instrument or only the glide.
//!
//! The presets belong to the player and not to a part: all parts share one set.

use digiwinds_core::perform::Tuning;
use digiwinds_core::synth::{ControllerConfig, FxMode, FxParams, GlideMode};
use digiwinds_core::EngineKind;
use serde_json::{json, Map, Value};

use crate::library::Library;
use crate::take::{
    controller_from_value, controller_to_value, fx_from_value, fx_to_value, tuning_from_value, tuning_to_value,
};

/// More would not be found again.
pub const MAX_PRESETS: usize = 64;
const NAME_LENGTH: usize = 40;
/// How a setting that is left alone is written.
const ANY: &str = "*";

/// The settings a preset can hold, in the order they are shown, with their names.
pub const SETTINGS: [(&str, &str); 7] = [
    ("sound", "Sound"),
    ("effects", "Effects"),
    ("glide", "Glide"),
    ("bend", "Pitch bend"),
    ("tuning", "Tuning"),
    ("volume", "Volume"),
    ("octave", "Octave below"),
];
/// Captured unless something else is asked for; the rest is `*`.
pub const USUAL: [&str; 3] = ["sound", "effects", "glide"];

/// The part of the controller settings that is played with. How the player's own controller is
/// measured (its breath range, curves and thresholds) is not a preset's business.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Glide {
    pub mode: GlideMode,
    /// Percent.
    pub scale: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bend {
    pub enabled: bool,
    /// Semitones; 0 is the sound's own.
    pub range: u8,
}

/// `None` leaves the setting as it is.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Settings {
    /// The id of a sound in the library.
    pub sound: Option<String>,
    pub effects: Option<FxParams>,
    pub glide: Option<Glide>,
    pub bend: Option<Bend>,
    pub tuning: Option<Tuning>,
    pub volume: Option<u8>,
    pub octave: Option<bool>,
}

fn same_effects(a: &FxParams, b: &FxParams) -> bool {
    // Only a rack of one's own listens to its numbers.
    a.mode == b.mode && (a.mode != FxMode::Custom || a == b)
}

impl Settings {
    /// Takes over what `from` has for the setting: a value, or `*`.
    pub fn take(&mut self, setting: &str, from: &Settings) -> Result<(), String> {
        match setting {
            "sound" => self.sound.clone_from(&from.sound),
            "effects" => self.effects = from.effects,
            "glide" => self.glide = from.glide,
            "bend" => self.bend = from.bend,
            "tuning" => self.tuning = from.tuning,
            "volume" => self.volume = from.volume,
            "octave" => self.octave = from.octave,
            other => return Err(format!("no preset setting {other}")),
        }
        Ok(())
    }

    /// Only the settings named.
    pub fn only<'a>(&self, names: impl IntoIterator<Item = &'a str>) -> Result<Settings, String> {
        let mut kept = Settings::default();
        names.into_iter().try_for_each(|name| kept.take(name, self))?;
        Ok(kept)
    }

    pub fn has(&self, setting: &str) -> bool {
        self.only([setting]).is_ok_and(|only| only != Settings::default())
    }

    /// `now` is as this preset wants it.
    pub fn agrees(&self, now: &Settings) -> bool {
        fn same<T: PartialEq>(wanted: &Option<T>, now: &Option<T>) -> bool {
            wanted.is_none() || wanted == now
        }
        let effects = match (&self.effects, &now.effects) {
            (Some(a), Some(b)) => same_effects(a, b),
            (wanted, _) => wanted.is_none(),
        };
        effects
            && same(&self.sound, &now.sound)
            && same(&self.glide, &now.glide)
            && same(&self.bend, &now.bend)
            && same(&self.tuning, &now.tuning)
            && same(&self.volume, &now.volume)
            && same(&self.octave, &now.octave)
    }

    pub fn to_value(&self) -> Value {
        let config = ControllerConfig::default();
        let glide = self.glide.map(|g| {
            let all = controller_to_value(&ControllerConfig { glide_mode: g.mode, ..config });
            json!({ "mode": all["glideMode"], "scale": g.scale })
        });
        let or_any = |value: Option<Value>| value.unwrap_or_else(|| ANY.into());
        json!({
            "sound": or_any(self.sound.as_deref().map(Value::from)),
            "effects": or_any(self.effects.as_ref().map(fx_to_value)),
            "glide": or_any(glide),
            "bend": or_any(self.bend.map(|b| json!({ "enabled": b.enabled, "range": b.range }))),
            "tuning": or_any(self.tuning.as_ref().map(tuning_to_value)),
            "volume": or_any(self.volume.map(Value::from)),
            "octave": or_any(self.octave.map(Value::from)),
        })
    }

    /// A setting that is not there is `*` too.
    pub fn from_value(value: &Value) -> Result<Settings, String> {
        let values = value.as_object().ok_or("settings are missing")?;
        if let Some(name) = values.keys().find(|k| !SETTINGS.iter().any(|(id, _)| id == k)) {
            return Err(format!("no preset setting {name}"));
        }
        let of = |name: &str| values.get(name).filter(|v| *v != ANY && !v.is_null());
        let wrong = |name: &str| format!("{name}: not a value for it");
        let percent = |v: &Value, max: u64| v.as_u64().filter(|v| *v <= max).map(|v| v as u8);
        let glide = |v: &Value| {
            let mut all = controller_to_value(&ControllerConfig::default());
            all["glideMode"] = v["mode"].clone();
            let mode = controller_from_value(all).ok()?.glide_mode;
            let scale = if v["scale"].is_null() { 100 } else { percent(&v["scale"], 200)?.max(10) };
            Some(Glide { mode, scale })
        };
        let bend = |v: &Value| Some(Bend { enabled: v["enabled"].as_bool()?, range: percent(&v["range"], 12)? });
        Ok(Settings {
            sound: of("sound").map(|v| v.as_str().map(str::to_string).ok_or_else(|| wrong("sound"))).transpose()?,
            effects: of("effects").map(|v| fx_from_value(v.clone())).transpose()?,
            glide: of("glide").map(|v| glide(v).ok_or_else(|| wrong("glide"))).transpose()?,
            bend: of("bend").map(|v| bend(v).ok_or_else(|| wrong("bend"))).transpose()?,
            tuning: of("tuning").map(|v| tuning_from_value(v.clone())).transpose()?,
            volume: of("volume").map(|v| percent(v, 100).ok_or_else(|| wrong("volume"))).transpose()?,
            octave: of("octave").map(|v| v.as_bool().ok_or_else(|| wrong("octave"))).transpose()?,
        })
    }

    /// Each setting in words; `*` is null. A sound that is not in the library is told by its id.
    pub fn texts(&self, library: &Library) -> Value {
        let sound = self.sound.as_deref().map(|id| match library.find(id) {
            Some((_, sound)) => library.title(sound),
            None => format!("{id} (missing)"),
        });
        let engine = self.sound.as_deref().and_then(|id| library.find(id)).map(|(_, s)| engine_text(s.engine()));
        json!({
            "sound": sound,
            "engine": engine,
            "effects": self.effects.map(|fx| fx.preset().map_or("Custom", |p| p.name)),
            "glide": self.glide.map(glide_text),
            "bend": self.bend.map(bend_text),
            "tuning": self.tuning.map(tuning_text),
            "volume": self.volume.map(|v| v.to_string()),
            "octave": self.octave.map(|on| if on { "On" } else { "Off" }),
        })
    }
}

pub fn engine_text(engine: EngineKind) -> &'static str {
    match engine {
        EngineKind::Ewi => "EWI",
        other => other.name(),
    }
}

fn glide_text(glide: Glide) -> String {
    let mode = match glide.mode {
        GlideMode::Off => return "Off".into(),
        GlideMode::AutoCc5 => "From controller",
        GlideMode::Cc65Gate => "By glide switch",
        GlideMode::Always => "Always",
    };
    match glide.scale {
        100 => mode.into(),
        scale => format!("{mode}, {scale} %"),
    }
}

fn bend_text(bend: Bend) -> String {
    match bend {
        Bend { enabled: false, .. } => "Off".into(),
        Bend { range: 0, .. } => "On".into(),
        Bend { range, .. } => format!("±{range} semitones"),
    }
}

fn tuning_text(tuning: Tuning) -> String {
    const ROOTS: [&str; 12] = ["C", "C#", "D", "Eb", "E", "F", "F#", "G", "G#", "A", "Bb", "B"];
    let name = tuning.temperament.label();
    let name = name.split(',').next().unwrap_or(name);
    match tuning.temperament.id() {
        "equal" => format!("A = {} Hz", tuning.a4),
        _ => format!("A = {} Hz, {name} on {}", tuning.a4, ROOTS[usize::from(tuning.root) % 12]),
    }
}

/// A MIDI message that acts as a button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// A control change going up through the middle: a footswitch or a button.
    Control(u8),
    /// A program change, by the number in the message (from 0).
    Program(u8),
}

/// What wind controllers send while playing, and what is not a control: no buttons.
fn plays(cc: u8) -> bool {
    matches!(cc, 0 | 1 | 2 | 5 | 6 | 7 | 11 | 32 | 38 | 65 | 98..=101) || cc >= 120
}

impl Trigger {
    /// What the message could be a button for.
    fn of(msg: u32) -> Option<Trigger> {
        let [status, d1] = [msg as u8, (msg >> 8) as u8 & 0x7f];
        match status & 0xf0 {
            0xb0 if !plays(d1) => Some(Trigger::Control(d1)),
            0xc0 => Some(Trigger::Program(d1)),
            _ => None,
        }
    }

    pub fn text(self) -> String {
        match self {
            Trigger::Control(cc) => format!("CC {cc}"),
            // As controllers show it.
            Trigger::Program(number) => format!("Program {}", u16::from(number) + 1),
        }
    }

    fn to_value(self) -> Value {
        let (kind, number) = match self {
            Trigger::Control(cc) => ("cc", cc),
            Trigger::Program(number) => ("program", number),
        };
        json!({ "type": kind, "number": number })
    }

    fn from_value(value: &Value) -> Result<Option<Trigger>, String> {
        if value.is_null() {
            return Ok(None);
        }
        let number = value["number"].as_u64().filter(|n| *n < 128).ok_or("a MIDI trigger needs a number to 127")? as u8;
        match value["type"].as_str() {
            Some("cc") if plays(number) => Err(format!("CC {number} is used for playing")),
            Some("cc") => Ok(Some(Trigger::Control(number))),
            Some("program") => Ok(Some(Trigger::Program(number))),
            _ => Err("a MIDI trigger is of type cc or program".into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preset {
    pub id: String,
    pub name: String,
    /// The digit on the computer's keyboard.
    pub key: Option<u8>,
    pub midi: Option<Trigger>,
    pub settings: Settings,
}

impl Preset {
    fn to_value(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "key": self.key,
            "midi": self.midi.map(Trigger::to_value),
            "settings": self.settings.to_value(),
        })
    }

    fn from_value(value: &Value) -> Result<Preset, String> {
        let name = clean_name(value["name"].as_str().unwrap_or_default())?;
        let fault = |e: String| format!("preset \"{name}\": {e}");
        Ok(Preset {
            id: value["id"].as_str().unwrap_or_default().into(),
            key: key_from(&value["key"]).map_err(fault)?,
            midi: Trigger::from_value(&value["midi"]).map_err(fault)?,
            settings: Settings::from_value(&value["settings"]).map_err(fault)?,
            name,
        })
    }
}

fn clean_name(name: &str) -> Result<String, String> {
    let name: String = name.trim().chars().filter(|c| !c.is_control()).take(NAME_LENGTH).collect();
    if name.is_empty() {
        Err("a preset needs a name".into())
    } else {
        Ok(name)
    }
}

fn key_from(value: &Value) -> Result<Option<u8>, String> {
    match value.as_u64() {
        _ if value.is_null() => Ok(None),
        Some(digit @ 0..=9) => Ok(Some(digit as u8)),
        _ => Err("a key is a digit from 0 to 9".into()),
    }
}

/// What a trigger does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    Use(String),
    /// Goes on in the list, or back.
    Step(i32),
    /// It was learnt for something, in these words.
    Learnt(String),
}

/// What the next MIDI button is wanted for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Wanted {
    Preset(String),
    Next,
    Previous,
}

#[derive(Debug, Clone, Default)]
pub struct Presets {
    list: Vec<Preset>,
    next: Option<Trigger>,
    previous: Option<Trigger>,
    learning: Option<Wanted>,
    removed: Option<(usize, Preset)>,
    /// Counts what clients see change.
    revision: u64,
    unsaved: bool,
}

impl Presets {
    /// What a first start offers: whole changes, and some that change one thing only.
    pub fn starters() -> Self {
        let fx = |name: &str| digiwinds_core::FX_PRESETS.iter().find(|p| p.name == name).map(|p| p.params);
        let glide = |mode| Some(Glide { mode, scale: 100 });
        let full = |sound: &str, effects: &str| Settings {
            sound: Some(sound.into()),
            effects: fx(effects),
            glide: glide(GlideMode::AutoCc5),
            ..Settings::default()
        };
        let effects = |name: &str| Settings { effects: fx(name), ..Settings::default() };
        let glides = |mode| Settings { glide: glide(mode), ..Settings::default() };
        let mut presets = Self::default();
        for (name, settings) in [
            ("Lyric lead", full("synth:dw-lyric-reed", "Sound's own")),
            ("Late-night tenor", full("hybrid:dw-midnight-sax", "Jazz club")),
            ("Concert flute", full("flute", "Studio room")),
            ("Cinema brass", full("synth:dw-cinema-brass", "Lush chorus and hall")),
            ("Cathedral voice", full("synth:dw-vox-seraph", "Ambient cathedral")),
            ("Glide off", glides(GlideMode::Off)),
            ("Glide always", glides(GlideMode::Always)),
            ("Dry", effects("Dry")),
        ] {
            presets.add(name.into(), settings).ok();
        }
        presets.unsaved = false;
        presets
    }

    pub fn list(&self) -> &[Preset] {
        &self.list
    }

    pub fn get(&self, id: &str) -> Option<&Preset> {
        self.list.iter().find(|p| p.id == id)
    }

    fn at(&self, id: &str) -> Result<usize, String> {
        self.list.iter().position(|p| p.id == id).ok_or_else(|| format!("there is no preset {id}"))
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn changed(&mut self) {
        self.revision += 1;
        self.unsaved = true;
    }

    /// The document to save, once after each change.
    pub fn to_save(&mut self) -> Option<Value> {
        std::mem::take(&mut self.unsaved).then(|| self.document())
    }

    /// Adds a preset at the end, on the first key that is free. Returns its id.
    pub fn add(&mut self, name: String, settings: Settings) -> Result<String, String> {
        if self.list.len() >= MAX_PRESETS {
            return Err(format!("no more than {MAX_PRESETS} presets"));
        }
        if settings == Settings::default() {
            return Err("a preset needs at least one setting that it changes".into());
        }
        let name = clean_name(&name)?;
        let taken = |name: &str| self.list.iter().any(|p| p.name == name);
        let mut unique = name.clone();
        let mut count = 2;
        while taken(&unique) {
            unique = format!("{name} {count}");
            count += 1;
        }
        let id = self.free_id();
        let key = (1..=9).chain([0]).find(|key| self.list.iter().all(|p| p.key != Some(*key)));
        self.list.push(Preset { id: id.clone(), name: unique, key, midi: None, settings });
        self.changed();
        Ok(id)
    }

    fn free_id(&self) -> String {
        let removed = self.removed.iter().map(|(_, p)| p);
        let numbers = self.list.iter().chain(removed).filter_map(|p| p.id.strip_prefix("preset-")?.parse::<u64>().ok());
        format!("preset-{}", numbers.max().unwrap_or(0) + 1)
    }

    /// Sets one setting to its value in `now`, or to `*`.
    pub fn keep(&mut self, id: &str, setting: &str, now: Option<&Settings>) -> Result<(), String> {
        let at = self.at(id)?;
        let mut settings = self.list[at].settings.clone();
        settings.take(setting, now.unwrap_or(&Settings::default()))?;
        if settings == Settings::default() {
            return Err("a preset needs at least one setting that it changes".into());
        }
        if now.is_some() && !settings.has(setting) {
            return Err("save the sound first: a draft cannot be part of a preset".into());
        }
        self.list[at].settings = settings;
        self.changed();
        Ok(())
    }

    /// The settings the preset has get their values in `now`.
    pub fn update(&mut self, id: &str, now: &Settings) -> Result<(), String> {
        let at = self.at(id)?;
        let has: Vec<&str> = SETTINGS.iter().map(|(name, _)| *name).filter(|s| self.list[at].settings.has(s)).collect();
        if has.iter().any(|name| !now.has(name)) {
            return Err("save the sound first: a draft cannot be part of a preset".into());
        }
        self.list[at].settings = now.only(has)?;
        self.changed();
        Ok(())
    }

    /// Changes `name`, `key` and `midi`. A key or a message does one thing: whoever had it loses it.
    pub fn edit(&mut self, id: &str, values: &Map<String, Value>) -> Result<(), String> {
        let at = self.at(id)?;
        let mut preset = self.list[at].clone();
        for (field, value) in values {
            match field.as_str() {
                "name" => preset.name = clean_name(value.as_str().unwrap_or_default())?,
                "key" => preset.key = key_from(value)?,
                "midi" => preset.midi = Trigger::from_value(value)?,
                other => return Err(format!("a preset has no {other}")),
            }
        }
        if let Some(trigger) = preset.midi {
            self.release(trigger);
        }
        for other in &mut self.list {
            other.key = other.key.filter(|key| Some(*key) != preset.key);
        }
        self.list[at] = preset;
        self.changed();
        Ok(())
    }

    fn release(&mut self, trigger: Trigger) {
        let free = |of: &mut Option<Trigger>| *of = of.filter(|t| *t != trigger);
        self.list.iter_mut().map(|p| &mut p.midi).for_each(free);
        [&mut self.next, &mut self.previous].into_iter().for_each(free);
    }

    /// The message that steps to the next (or previous) preset; null takes it away.
    pub fn set_step(&mut self, forward: bool, midi: &Value) -> Result<(), String> {
        let trigger = Trigger::from_value(midi)?;
        trigger.into_iter().for_each(|t| self.release(t));
        *(if forward { &mut self.next } else { &mut self.previous }) = trigger;
        self.changed();
        Ok(())
    }

    /// The next MIDI button that arrives is for this: a preset's id, `next` or `previous`.
    pub fn learn(&mut self, wanted: Option<&str>) -> Result<(), String> {
        self.learning = match wanted {
            None => None,
            Some("next") => Some(Wanted::Next),
            Some("previous") => Some(Wanted::Previous),
            Some(id) => Some(Wanted::Preset(self.list[self.at(id)?].id.clone())),
        };
        self.revision += 1;
        Ok(())
    }

    pub fn move_to(&mut self, id: &str, to: usize) -> Result<(), String> {
        let preset = self.list.remove(self.at(id)?);
        self.list.insert(to.min(self.list.len()), preset);
        self.changed();
        Ok(())
    }

    pub fn remove(&mut self, id: &str) -> Result<(), String> {
        let at = self.at(id)?;
        let preset = self.list.remove(at);
        self.learning = self.learning.take().filter(|w| *w != Wanted::Preset(preset.id.clone()));
        self.removed = Some((at, preset));
        self.changed();
        Ok(())
    }

    /// Brings back the preset removed last, without a key or message that is taken by now.
    pub fn restore(&mut self) -> Result<(), String> {
        let (at, mut preset) = self.removed.take().ok_or("no preset was removed")?;
        preset.key = preset.key.filter(|key| self.list.iter().all(|p| p.key != Some(*key)));
        preset.midi = preset.midi.filter(|midi| self.act(*midi).is_none());
        self.list.insert(at.min(self.list.len()), preset);
        self.changed();
        Ok(())
    }

    /// The preset `step` further in the list than `from`, around its ends.
    pub fn step(&self, from: Option<&str>, step: i32) -> Option<&Preset> {
        let count = self.list.len() as i32;
        let at = from.and_then(|id| self.at(id).ok());
        let next = match at {
            Some(at) => (at as i32 + step).rem_euclid(count.max(1)),
            None if step < 0 => count - 1,
            None => 0,
        };
        self.list.get(usize::try_from(next).ok()?)
    }

    fn act(&self, trigger: Trigger) -> Option<Act> {
        let preset = self.list.iter().find(|p| p.midi == Some(trigger));
        match preset {
            Some(preset) => Some(Act::Use(preset.id.clone())),
            None if self.next == Some(trigger) => Some(Act::Step(1)),
            None if self.previous == Some(trigger) => Some(Act::Step(-1)),
            None => None,
        }
    }

    /// What a channel message does here, if it is a button. `down` remembers which are pressed.
    pub fn hear(&mut self, msg: u32, down: &mut u128) -> Option<Act> {
        let trigger = Trigger::of(msg)?;
        if let Trigger::Control(cc) = trigger {
            let bit = 1 << cc;
            let (was, is) = (*down & bit != 0, (msg >> 16) & 0x7f >= 64);
            *down = if is { *down | bit } else { *down & !bit };
            // Once per press.
            if was || !is {
                return None;
            }
        }
        let Some(wanted) = self.learning.take() else { return self.act(trigger) };
        self.release(trigger);
        let what = match wanted {
            Wanted::Next => {
                self.next = Some(trigger);
                "the next preset".into()
            }
            Wanted::Previous => {
                self.previous = Some(trigger);
                "the previous preset".into()
            }
            Wanted::Preset(id) => {
                let preset = self.list.iter_mut().find(|p| p.id == id)?;
                preset.midi = Some(trigger);
                format!("\"{}\"", preset.name)
            }
        };
        self.changed();
        Some(Act::Learnt(format!("{} is now for {what}", trigger.text())))
    }

    /// Whether the message does something here, for those who look at what arrives.
    pub fn bound(&self, msg: u32) -> Option<&'static str> {
        self.act(Trigger::of(msg)?).map(|act| match act {
            Act::Step(1..) => "next preset",
            Act::Step(_) => "previous preset",
            _ => "a preset",
        })
    }

    pub fn document(&self) -> Value {
        json!({
            "version": 1,
            "presets": self.list.iter().map(Preset::to_value).collect::<Vec<_>>(),
            "next": self.next.map(Trigger::to_value),
            "previous": self.previous.map(Trigger::to_value),
        })
    }

    /// Takes the presets of a document in place of those here, all or none.
    pub fn load(&mut self, document: &Value) -> Result<(), String> {
        if document["version"].as_u64() != Some(1) {
            return Err("not a file of presets (\"version\": 1 is required)".into());
        }
        let found = document["presets"].as_array().ok_or("the presets are missing")?;
        if found.len() > MAX_PRESETS {
            return Err(format!("no more than {MAX_PRESETS} presets"));
        }
        let mut new = Self::default();
        for value in found {
            let mut preset = Preset::from_value(value)?;
            if preset.id.is_empty() || ["next", "previous"].contains(&&*preset.id) || new.get(&preset.id).is_some() {
                preset.id = new.free_id();
            }
            preset.key = preset.key.filter(|key| new.list.iter().all(|p| p.key != Some(*key)));
            preset.midi = preset.midi.filter(|midi| new.act(*midi).is_none());
            new.list.push(preset);
        }
        for (name, forward) in [("next", true), ("previous", false)] {
            let midi = Trigger::from_value(&document[name])?;
            if midi.is_some_and(|midi| new.act(midi).is_none()) {
                *(if forward { &mut new.next } else { &mut new.previous }) = midi;
            }
        }
        *self = Self { revision: self.revision, ..new };
        self.changed();
        Ok(())
    }

    /// The document, and for the eye: each setting in words, and what is going on.
    pub fn view(&self, library: &Library) -> Value {
        let trigger = |t: Option<Trigger>| t.map(Trigger::text);
        let mut view = self.document();
        for (preset, shown) in self.list.iter().zip(view["presets"].as_array_mut().into_iter().flatten()) {
            shown["texts"] = preset.settings.texts(library);
            shown["midiText"] = trigger(preset.midi).into();
        }
        view["nextText"] = trigger(self.next).into();
        view["previousText"] = trigger(self.previous).into();
        view["removed"] = self.removed.as_ref().map(|(_, p)| p.name.clone()).into();
        view["learning"] = match &self.learning {
            None => Value::Null,
            Some(Wanted::Next) => "next".into(),
            Some(Wanted::Previous) => "previous".into(),
            Some(Wanted::Preset(id)) => id.clone().into(),
        };
        view
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cc(number: u32, value: u32) -> u32 {
        0xb0 | number << 8 | value << 16
    }

    fn glide_off() -> Settings {
        Settings { glide: Some(Glide { mode: GlideMode::Off, scale: 100 }), ..Settings::default() }
    }

    #[test]
    fn the_starters_name_sounds_that_exist_and_survive_a_file() {
        let (starters, library) = (Presets::starters(), Library::factory());
        assert_eq!(starters.list().len(), 8);
        for preset in starters.list() {
            let sound = preset.settings.sound.as_deref();
            assert!(sound.is_none_or(|id| library.find(id).is_some()), "{}: {sound:?}", preset.name);
            assert!(preset.settings.sound.is_none() || preset.settings.effects.is_some(), "{}", preset.name);
        }
        let mut read = Presets::default();
        read.load(&starters.document()).unwrap();
        assert_eq!(read.list(), starters.list());
        assert_eq!(read.document()["presets"][5]["settings"]["sound"], "*");
        assert_eq!(starters.view(&library)["presets"][1]["texts"]["sound"], "Soul Tenor Sax");
        // Nothing to save until something was changed.
        assert_eq!((Presets::starters().to_save(), read.to_save().is_some(), read.to_save()), (None, true, None));
    }

    #[test]
    fn every_setting_survives_a_file() {
        let settings = Settings {
            sound: Some("flute".into()),
            effects: Some(FxParams { mode: FxMode::Custom, drive: 12, ..FxParams::default() }),
            glide: Some(Glide { mode: GlideMode::Always, scale: 150 }),
            bend: Some(Bend { enabled: true, range: 3 }),
            tuning: Some(Tuning { a4: 415, ..Tuning::default() }),
            volume: Some(70),
            octave: Some(true),
        };
        assert_eq!(Settings::from_value(&settings.to_value()), Ok(settings.clone()));
        let texts = settings.texts(&Library::factory());
        assert_eq!((&texts["effects"], &texts["glide"]), (&json!("Custom"), &json!("Always, 150 %")));
        assert_eq!((&texts["bend"], &texts["tuning"]), (&json!("±3 semitones"), &json!("A = 415 Hz")));
        for (name, _) in SETTINGS {
            assert!(settings.has(name) && !Settings::default().has(name), "{name}");
            let one = settings.only([name]).unwrap();
            assert_eq!(Settings::from_value(&json!({ name: settings.to_value()[name] })), Ok(one.clone()));
            assert!(one.agrees(&settings));
            assert!(!one.agrees(&Settings::default()), "{name}");
        }
        for wrong in [json!({ "volume": 101 }), json!({ "breath": 1 }), json!({ "glide": { "mode": "fast" } })] {
            assert!(Settings::from_value(&wrong).is_err());
        }
    }

    #[test]
    fn a_key_or_a_message_does_one_thing() {
        let mut presets = Presets::default();
        let [a, b] = ["A", "A"].map(|name| presets.add(name.into(), glide_off()).unwrap());
        assert_eq!((presets.get(&b).unwrap().name.as_str(), presets.get(&b).unwrap().key), ("A 2", Some(2)));
        let edit = |presets: &mut Presets, id: &str, values: Value| presets.edit(id, values.as_object().unwrap());
        edit(&mut presets, &b, json!({ "key": 1, "midi": { "type": "cc", "number": 80 } })).unwrap();
        assert_eq!((presets.get(&a).unwrap().key, presets.get(&b).unwrap().key), (None, Some(1)));
        edit(&mut presets, &a, json!({ "midi": { "type": "cc", "number": 80 } })).unwrap();
        assert_eq!(presets.get(&b).unwrap().midi, None);
        for wrong in [json!({ "name": " " }), json!({ "key": 10 }), json!({ "midi": { "type": "cc", "number": 2 } })] {
            assert!(edit(&mut presets, &a, wrong).is_err());
        }
        presets.remove(&a).unwrap();
        presets.set_step(true, &json!({ "type": "cc", "number": 80 })).unwrap();
        presets.restore().unwrap();
        assert_eq!((presets.list()[0].id.as_str(), presets.list()[0].midi), (a.as_str(), None));
        assert!(presets.restore().is_err());
        assert!(presets.keep(&a, "glide", None).is_err(), "nothing would be left of it");
    }

    #[test]
    fn a_button_counts_once_per_press_and_can_be_learnt() {
        let mut presets = Presets::default();
        let id = presets.add("A".into(), glide_off()).unwrap();
        let mut down = 0;
        presets.learn(Some(&id)).unwrap();
        // Playing teaches nothing.
        for msg in [cc(2, 100), cc(5, 90), cc(65, 127), 0x90 | 60 << 8 | 100 << 16, cc(80, 0)] {
            assert_eq!(presets.hear(msg, &mut down), None);
        }
        assert_eq!(presets.hear(cc(80, 127), &mut down), Some(Act::Learnt("CC 80 is now for \"A\"".into())));
        assert_eq!(presets.hear(cc(80, 100), &mut down), None, "still down");
        assert_eq!(presets.hear(cc(80, 0), &mut down), None);
        assert_eq!(presets.hear(cc(80, 127), &mut down), Some(Act::Use(id.clone())));
        presets.learn(Some("next")).unwrap();
        assert!(matches!(presets.hear(0xc1 | 4 << 8, &mut down), Some(Act::Learnt(_))));
        assert_eq!(presets.hear(0xc1 | 4 << 8, &mut down), Some(Act::Step(1)));
        assert_eq!((presets.bound(cc(80, 0)), presets.bound(cc(81, 0))), (Some("a preset"), None));
    }

    #[test]
    fn stepping_goes_around() {
        let presets = Presets::starters();
        let step = |from: Option<&str>, by| presets.step(from, by).unwrap().name.clone();
        assert_eq!([step(None, 1), step(None, -1)], ["Lyric lead", "Dry"]);
        assert_eq!([step(Some("preset-8"), 1), step(Some("preset-1"), -1)], ["Lyric lead", "Dry"]);
        assert!(Presets::default().step(None, 1).is_none());
    }

    #[test]
    fn a_damaged_document_changes_nothing() {
        let mut presets = Presets::starters();
        for wrong in [json!({}), json!({ "version": 1, "presets": [{ "name": "A", "settings": { "volume": "x" } }] })] {
            assert!(presets.load(&wrong).is_err());
            assert_eq!(presets.list().len(), 8);
        }
    }
}
