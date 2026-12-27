//! Sound documents, version 1: tagged JSON for one sound. One document per model:
//! spectral, waveguide, hybrid, synth or EWI emulation.
//!
//! Loading is parse → migrate → validate → resolve; preparing for a sample rate is
//! [`digiwinds_core::render::Voice::prepare`]. A document carries every parameter, so new
//! defaults cannot retune a saved sound.

use std::io::Write;
use std::path::Path;

use digiwinds_core::instrument::synth::{Kind, Layer, Route, SynthProfile, LAYERS, ROUTES};
use digiwinds_core::instrument::{
    waveguide::{Exciter, WG_CLARINET},
    Formant, HybridProfile, Profile, WgProfile, CLARINET, DW_MIDNIGHT_SAX,
};
use digiwinds_core::perform::Value as Played;
use digiwinds_core::render::{Model, Renderer, Voice};
use digiwinds_core::synth::SynthExt;
use digiwinds_core::{EngineKind, EwiPatch, PATCH_LENGTH};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::library::{built_in_id, instrument_of, Origin, Sound};
use crate::params::{
    self, ParamDesc, EXT_PARAMS, HYBRID_PARAMS, LAYER_PARAMS, PATCH_PARAMS, ROUTE_PARAMS, SPECTRAL_PARAMS,
    SYNTH_PARAMS, WAVEGUIDE_PARAMS,
};

pub const FORMAT: &str = "digiwinds-sound";
pub const VERSION: u64 = 1;
const MODEL_VERSION: u64 = 1;
const MAX_BYTES: usize = 256 * 1024;
const TOP_KEYS: [&str; 10] =
    ["format", "version", "id", "name", "family", "refNote", "model", "origin", "credits", "license"];
const MAX_ABOUT: usize = 1000;
const EXCITERS: [(&str, Exciter); 5] = [
    ("reed", Exciter::Reed),
    ("doubleReed", Exciter::DoubleReed),
    ("jet", Exciter::Jet),
    ("lips", Exciter::Lips),
    ("bowed", Exciter::Bowed),
];

/// What a sound was made from, who made it, and what others may do with it. Free text for people;
/// it travels with copies of the sound and changes nothing that is heard.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct About {
    /// The sound or the recordings it was made from.
    pub origin: Option<String>,
    pub credits: Option<String>,
    /// Best an SPDX identifier, such as `CC-BY-4.0`.
    pub license: Option<String>,
}

impl About {
    fn fields(&self) -> [(&'static str, &Option<String>); 3] {
        [("origin", &self.origin), ("credits", &self.credits), ("license", &self.license)]
    }

    fn field(&mut self, key: &str) -> Option<&mut Option<String>> {
        Some(match key {
            "origin" => &mut self.origin,
            "credits" => &mut self.credits,
            "license" => &mut self.license,
            _ => return None,
        })
    }

    /// Sets a field; an empty text clears it.
    pub fn set(&mut self, key: &str, text: &str) -> Result<(), String> {
        let field = self.field(key).ok_or_else(|| format!("no field {key}"))?;
        let text = text.trim();
        if text.len() > MAX_ABOUT {
            return Err(format!("{key} has more than {MAX_ABOUT} characters"));
        }
        *field = (!text.is_empty()).then(|| text.into());
        Ok(())
    }

    /// The fields that are filled in.
    pub fn to_value(&self) -> Value {
        self.fields().into_iter().filter_map(|(key, text)| Some((key.to_string(), json!(text.as_ref()?)))).collect()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SoundDocument {
    pub id: String,
    pub name: String,
    /// The instrument this is a version of; also links it across engines, for A/B.
    pub family: Option<String>,
    pub ref_note: u8,
    pub about: About,
    /// Complete parameters. Profile ids and names are empty: the document's are the labels.
    pub model: Model,
}

/// One problem, with the path of the field it is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub path: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub Vec<Issue>);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let all: Vec<String> = self.0.iter().map(|i| format!("{}: {}", i.path, i.message)).collect();
        f.write_str(&all.join("; "))
    }
}

impl std::error::Error for Error {}

fn fail(path: &str, message: impl Into<String>) -> Error {
    Error(vec![Issue { path: path.into(), message: message.into() }])
}

/// The shortest decimal that reads back as the same `f32`.
fn number(v: f32) -> Value {
    let shortest: f64 = format!("{v}").parse().unwrap_or(0.0);
    json!(shortest)
}

/// The document's tag for a model.
pub fn model_type(model: &Model) -> &'static str {
    match model {
        Model::Spectral(_) => "spectral",
        Model::Waveguide(_) => "waveguide",
        Model::Hybrid(_) => "hybrid",
        Model::Synth(_) => "synth",
        Model::Ewi { .. } => "ewi",
    }
}

fn exciter_name(exciter: Exciter) -> &'static str {
    EXCITERS.iter().find(|e| e.1 == exciter).map_or("reed", |e| e.0)
}

fn values<T>(table: &'static [ParamDesc<T>], from: &T) -> Vec<(&'static str, f32)> {
    table.iter().map(|p| (p.key, (p.get)(from))).collect()
}

/// The model's parameters by document section, in canonical order.
pub fn sections(model: &Model) -> Vec<(&'static str, Vec<(&'static str, f32)>)> {
    match model {
        Model::Spectral(p) => vec![("parameters", values(SPECTRAL_PARAMS, p))],
        Model::Waveguide(p) => vec![("parameters", values(WAVEGUIDE_PARAMS, p))],
        Model::Hybrid(p) => vec![
            ("parameters", values(HYBRID_PARAMS, p)),
            ("waveguide", values(WAVEGUIDE_PARAMS, &p.wg)),
            ("spectral", values(SPECTRAL_PARAMS, &p.sp)),
        ],
        Model::Synth(p) => {
            let layers = LAYER_NAMES.into_iter().zip(&p.layers).map(|(name, l)| (name, values(LAYER_PARAMS, l)));
            let routes = ROUTE_NAMES.into_iter().zip(&p.routes).filter(|(_, r)| r.is_used());
            let routes = routes.map(|(name, r)| (name, values(ROUTE_PARAMS, r)));
            std::iter::once(("parameters", values(SYNTH_PARAMS, p))).chain(layers).chain(routes).collect()
        }
        Model::Ewi { ext, .. } => vec![("parameters", values(EXT_PARAMS, ext))],
    }
}

/// How the parameters of a synth sound's layers and routes are addressed: `layer1.cutoff_hz`.
const LAYER_NAMES: [&str; LAYERS] = ["layer1", "layer2", "layer3", "layer4"];
const ROUTE_NAMES: [&str; ROUTES] = [
    "route1", "route2", "route3", "route4", "route5", "route6", "route7", "route8", "route9", "route10", "route11",
    "route12", "route13", "route14", "route15", "route16", "route17", "route18", "route19", "route20", "route21",
    "route22", "route23", "route24",
];

/// The used routes first and nothing left over in what is not used: equal documents are equal models.
fn tidy(p: &mut SynthProfile) {
    let used: Vec<Route> = p.routes.into_iter().filter(Route::is_used).collect();
    p.routes = [Route::NONE; ROUTES];
    p.routes[..used.len()].copy_from_slice(&used);
    for layer in p.layers.iter_mut().filter(|l| l.kind == Kind::Off) {
        *layer = Layer::OFF;
    }
}

/// The values of one table as they stand in a document: choices by name.
fn written<T>(table: &'static [ParamDesc<T>], from: &T) -> Map<String, Value> {
    let value = |p: &ParamDesc<T>| {
        let v = (p.get)(from);
        p.choices.get(v as usize).map_or_else(|| number(v), |name| json!(name))
    };
    table.iter().map(|p| (p.key.to_string(), value(p))).collect()
}

fn set_in<T>(table: &'static [ParamDesc<T>], target: &mut T, path: &str, key: &str, value: f32) -> Result<(), Error> {
    let desc = params::find(table, key).ok_or_else(|| fail(path, "unknown parameter"))?;
    if !value.is_finite() || value < desc.min || value > desc.max {
        return Err(fail(path, format!("{value} is outside {}..{}", desc.min, desc.max)));
    }
    (desc.set)(target, value);
    if (desc.get)(target) != value {
        return Err(fail(path, "must be a whole number"));
    }
    Ok(())
}

/// A value as typed: a number, or the name of a choice such as `layer1.filter=ladder12`.
pub fn parse_value(key: &str, text: &str) -> Result<f32, String> {
    if let Ok(value) = text.parse() {
        return Ok(value);
    }
    let own = |names: &[&str]| key.split_once('.').filter(|(part, _)| names.contains(part)).map(|(_, k)| k);
    let choices = if let Some(k) = own(&LAYER_NAMES) {
        LAYER_PARAMS.iter().find(|p| p.key == k).map(|p| p.choices)
    } else if let Some(k) = own(&ROUTE_NAMES) {
        ROUTE_PARAMS.iter().find(|p| p.key == k).map(|p| p.choices)
    } else {
        SYNTH_PARAMS.iter().find(|p| p.key == key).map(|p| p.choices)
    }
    .unwrap_or_default();
    match choices.iter().position(|name| *name == text) {
        Some(i) => Ok(i as f32),
        None if choices.is_empty() => Err(format!("{key}={text}: not a number")),
        None => Err(format!("{key}={text}: not one of {}", choices.join(", "))),
    }
}

/// Sets one parameter, checking its range. A hybrid's branches are `waveguide.<key>` and
/// `spectral.<key>`.
pub fn set_parameter(model: &mut Model, key: &str, value: f32) -> Result<(), Error> {
    let path = format!("parameters.{key}");
    match model {
        Model::Spectral(p) => set_in(SPECTRAL_PARAMS, &mut **p, &path, key, value),
        Model::Waveguide(p) => set_in(WAVEGUIDE_PARAMS, &mut **p, &path, key, value),
        Model::Hybrid(p) => match key.split_once('.') {
            Some(("waveguide", k)) => set_in(WAVEGUIDE_PARAMS, &mut p.wg, key, k, value),
            Some(("spectral", k)) => set_in(SPECTRAL_PARAMS, &mut p.sp, key, k, value),
            _ => set_in(HYBRID_PARAMS, &mut **p, &path, key, value),
        },
        Model::Synth(p) => {
            let place = |names: &[&str], name: &str| names.iter().position(|n| *n == name);
            match key.split_once('.') {
                Some((name, k)) if place(&LAYER_NAMES, name).is_some() => {
                    set_in(LAYER_PARAMS, &mut p.layers[place(&LAYER_NAMES, name).unwrap_or(0)], key, k, value)
                }
                Some((name, k)) if place(&ROUTE_NAMES, name).is_some() => {
                    set_in(ROUTE_PARAMS, &mut p.routes[place(&ROUTE_NAMES, name).unwrap_or(0)], key, k, value)
                }
                _ => set_in(SYNTH_PARAMS, &mut **p, &path, key, value),
            }
        }
        Model::Ewi { patch, ext } => match key.strip_prefix("patch.") {
            Some(k) => {
                let patch = patch.as_deref_mut().ok_or_else(|| fail(&path, "there is no patch"))?;
                set_in(PATCH_PARAMS, patch, key, k, value)
            }
            None => set_in(EXT_PARAMS, ext, &path, key, value),
        },
    }
}

/// One parameter as an editor shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Parameter {
    /// What [`set_parameter`] takes.
    pub key: String,
    /// Parameters shown together.
    pub group: String,
    pub unit: &'static str,
    pub min: f32,
    pub max: f32,
    pub log: bool,
    pub integer: bool,
    pub applies_with: Option<&'static str>,
    /// Names of the values 0, 1, 2 … if it is a choice.
    pub choices: &'static [&'static str],
    pub value: f32,
}

fn describe<T: Clone>(out: &mut Vec<Parameter>, table: &'static [ParamDesc<T>], from: &T, prefix: &str, group: &str) {
    for desc in table {
        let value = (desc.get)(from);
        let group = desc.key.split_once('.').map_or(group, |(g, _)| g);
        // A probe tells a whole-number or on/off field.
        let mut probe = from.clone();
        (desc.set)(&mut probe, desc.min + 0.5);
        let integer = (desc.get)(&probe) != desc.min + 0.5;
        out.push(Parameter {
            key: format!("{prefix}{}", desc.key),
            group: group.into(),
            unit: desc.unit,
            min: desc.min,
            max: desc.max,
            log: desc.log,
            integer,
            applies_with: desc.applies_with,
            choices: desc.choices,
            value,
        });
    }
}

/// Every editable parameter of a model, the patch of a synth sound included.
pub fn parameters(model: &Model) -> Vec<Parameter> {
    let mut out = Vec::new();
    match model {
        Model::Spectral(p) => describe(&mut out, SPECTRAL_PARAMS, p, "", "spectral"),
        Model::Waveguide(p) => describe(&mut out, WAVEGUIDE_PARAMS, p, "", "waveguide"),
        Model::Hybrid(p) => {
            describe(&mut out, HYBRID_PARAMS, p, "", "hybrid");
            describe(&mut out, WAVEGUIDE_PARAMS, &p.wg, "waveguide.", "waveguide");
            describe(&mut out, SPECTRAL_PARAMS, &p.sp, "spectral.", "spectral");
        }
        Model::Synth(p) => {
            // A layer that is off shows only its switch; of the free routes one is shown.
            for (i, (name, layer)) in LAYER_NAMES.into_iter().zip(&p.layers).enumerate() {
                let table = if layer.kind == Kind::Off { &LAYER_PARAMS[..1] } else { LAYER_PARAMS };
                describe(&mut out, table, layer, &format!("{name}."), &format!("layer {}", i + 1));
            }
            let mut free = 1;
            for (name, route) in ROUTE_NAMES.into_iter().zip(&p.routes) {
                let blank = *route == Route::NONE;
                if !blank || free > 0 {
                    describe(&mut out, ROUTE_PARAMS, route, &format!("{name}."), "modulation");
                }
                free -= i32::from(blank && free > 0);
            }
            let from = out.len();
            describe(&mut out, SYNTH_PARAMS, p, "", "playing");
            for p in &mut out[from..] {
                let starts = |names: &[&str]| names.iter().any(|n| p.key.starts_with(n));
                p.group = match () {
                    _ if starts(&["env"]) => "envelopes",
                    _ if starts(&["lfo"]) => "lfos",
                    _ if starts(&["body", "drive", "gain"]) => "body and drive",
                    _ if starts(&["chorus", "delay", "hall"]) => "effects",
                    _ => "playing",
                }
                .into();
            }
        }
        Model::Ewi { patch, ext } => {
            if let Some(patch) = patch {
                describe(&mut out, PATCH_PARAMS, patch, "patch.", "patch");
            }
            describe(&mut out, EXT_PARAMS, ext, "", "extended");
        }
    }
    out
}

/// A model without labels: two sounds with the same audio compare equal.
fn unlabelled(model: &Model) -> Model {
    let mut model = model.clone();
    match &mut model {
        Model::Spectral(p) => (p.id, p.name) = ("", ""),
        Model::Waveguide(p) => (p.id, p.name) = ("", ""),
        Model::Hybrid(p) => {
            (p.id, p.name) = ("", "");
            (p.wg.id, p.wg.name) = ("", "");
            (p.sp.id, p.sp.name) = ("", "");
        }
        Model::Synth(p) => tidy(p),
        Model::Ewi { .. } => {}
    }
    model
}

/// Hash of the resolved content: independent of labels, JSON layout and key order.
pub fn model_hash(model: &Model) -> String {
    let mut hash = Sha256::new();
    hash.update(format!("{}/{MODEL_VERSION}\n", model_type(model)));
    match model {
        Model::Waveguide(p) => hash.update(format!("exciter={}\n", exciter_name(p.exciter))),
        Model::Hybrid(p) => hash.update(format!("exciter={}\n", exciter_name(p.wg.exciter))),
        Model::Ewi { patch: Some(patch), .. } => hash.update(patch.to_bytes()),
        _ => {}
    }
    for (section, values) in sections(model) {
        if section != "parameters" {
            hash.update(format!("[{section}]\n"));
        }
        for (key, value) in values {
            hash.update(format!("{key}={:08x}\n", value.to_bits()));
        }
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

impl SoundDocument {
    /// A document of `model`. Fails for an EWI model without a patch.
    pub fn new(id: &str, name: &str, family: Option<&str>, ref_note: u8, model: &Model) -> Result<Self, Error> {
        if matches!(model, Model::Ewi { patch: None, .. }) {
            return Err(fail("patch", "there is no patch"));
        }
        Ok(Self {
            id: id.into(),
            name: name.into(),
            family: family.map(Into::into),
            ref_note: ref_note.min(127),
            about: About::default(),
            model: unlabelled(model),
        })
    }

    /// A copy of a sound under another id and name. It says what it was made from.
    pub fn copy_of(sound: &Sound, id: &str, name: &str) -> Result<Self, Error> {
        let family = sound.family.as_deref().unwrap_or(&sound.instrument);
        let mut about = sound.about.clone();
        if about.origin.is_none() {
            about.origin = match &sound.origin {
                Origin::Factory => Some(format!("DigiWinds sound {}", sound.id)),
                Origin::Bank(display) => Some(format!("Program {display:02} of a loaded EWI bank")),
                Origin::File(_) => None,
            };
        }
        Ok(Self { about, ..Self::new(id, name, Some(family), sound.ref_note, &sound.model)? })
    }

    pub fn to_value(&self) -> Value {
        let mut model = json!({ "type": model_type(&self.model), "version": MODEL_VERSION });
        match &self.model {
            Model::Waveguide(p) => model["exciter"] = json!(exciter_name(p.exciter)),
            Model::Hybrid(p) => model["exciter"] = json!(exciter_name(p.wg.exciter)),
            _ => {}
        }
        let mut doc = json!({
            "format": FORMAT,
            "version": VERSION,
            "id": self.id,
            "name": self.name,
            "refNote": self.ref_note,
            "model": model,
        });
        if let Model::Synth(p) = &self.model {
            let used = p.layers.iter().rposition(|l| l.kind != Kind::Off).map_or(0, |i| i + 1);
            let layers: Vec<_> = p.layers[..used].iter().map(|l| written(LAYER_PARAMS, l)).collect();
            let routes = p.routes.iter().filter(|r| r.is_used()).map(|r| {
                let mut route = written(ROUTE_PARAMS, r);
                // What it does without these never changes, so they may be left out.
                let plain = written(ROUTE_PARAMS, &Route::NONE);
                route.retain(|key, value| !ROUTE_OPTIONAL.contains(&key.as_str()) || plain[key] != *value);
                route
            });
            doc["parameters"] = json!(written(SYNTH_PARAMS, p));
            doc["layers"] = json!(layers);
            doc["modulation"] = routes.map(Value::Object).collect();
        }
        for (section, values) in sections(&self.model) {
            if matches!(self.model, Model::Synth(_)) {
                break;
            }
            let map: Map<String, Value> = values.into_iter().map(|(k, v)| (k.to_string(), number(v))).collect();
            doc[section] = Value::Object(map);
        }
        if let Model::Ewi { patch: Some(patch), .. } = &self.model {
            doc["patch"] = json!(patch.to_bytes().to_vec());
        }
        if let Some(family) = &self.family {
            doc["family"] = json!(family);
        }
        for (key, text) in self.about.fields() {
            if let Some(text) = text {
                doc[key] = json!(text);
            }
        }
        doc
    }

    pub fn to_json(&self) -> String {
        format!("{:#}\n", self.to_value())
    }

    pub fn hash(&self) -> String {
        model_hash(&self.model)
    }

    pub fn into_sound(self, origin: Origin) -> Sound {
        Sound {
            instrument: instrument_of(&self.id).into(),
            family: self.family,
            id: self.id,
            name: self.name,
            ref_note: self.ref_note,
            about: self.about,
            model: self.model,
            origin,
        }
    }
}

/// Brings an older document up to the current version. There is only version 1 so far.
fn migrate(doc: Value) -> Result<Value, Error> {
    match doc.get("version").and_then(Value::as_u64) {
        Some(VERSION) => Ok(doc),
        Some(v) => Err(fail("version", format!("version {v} is not supported (this build reads {VERSION})"))),
        None => Err(fail("version", "missing")),
    }
}

pub fn parse(text: &str) -> Result<SoundDocument, Error> {
    if text.len() > MAX_BYTES {
        return Err(fail("", "document is too large"));
    }
    let doc: Value = serde_json::from_str(text).map_err(|e| fail("", format!("not JSON: {e}")))?;
    from_value(doc)
}

/// What a route may leave out: no `via`, `curve` 1, `threshold` 0.
const ROUTE_OPTIONAL: [&str; 3] = ["via", "curve", "threshold"];

/// Every parameter of `table` must be present in the section, but for the optional ones, and nothing else.
fn read_section<T>(
    object: &Map<String, Value>,
    section: &str,
    table: &'static [ParamDesc<T>],
    target: &mut T,
    issues: &mut Vec<Issue>,
) {
    match object.get(section).and_then(Value::as_object) {
        Some(values) => read_values(values, section, table, target, params::optional, issues),
        None => issues.push(Issue { path: section.into(), message: "missing".into() }),
    }
}

/// `optional` names the parameters that may be missing.
fn read_values<T>(
    values: &Map<String, Value>,
    section: &str,
    table: &'static [ParamDesc<T>],
    target: &mut T,
    optional: fn(&str) -> bool,
    issues: &mut Vec<Issue>,
) {
    let mut note = |path: String, message: &str| issues.push(Issue { path, message: message.into() });
    for key in values.keys().filter(|k| params::find(table, k).is_none()) {
        note(format!("{section}.{key}"), "unknown parameter");
    }
    for desc in table {
        let path = format!("{section}.{}", desc.key);
        if !desc.choices.is_empty() {
            let name = values.get(desc.key).map(|v| v.as_str().unwrap_or_default());
            match name.map(|name| desc.choices.iter().position(|c| *c == name)) {
                None if optional(desc.key) => (desc.set)(target, desc.default),
                None => note(path, "missing"),
                Some(Some(i)) => (desc.set)(target, i as f32),
                Some(None) if desc.choices.len() > 20 => note(path, "no such name; dw-lab params lists them"),
                Some(None) => note(path, &format!("expected one of {}", desc.choices.join(", "))),
            }
            continue;
        }
        match values.get(desc.key).map(Value::as_f64) {
            None if optional(desc.key) => (desc.set)(target, desc.default),
            None => note(path, "missing"),
            Some(None) => note(path, "expected a number"),
            Some(Some(v)) => {
                if let Err(e) = set_in(table, target, &path, desc.key, v as f32) {
                    note(path, &e.0[0].message);
                }
            }
        }
    }
}

/// Starting points whose every number a document then replaces.
fn blank_waveguide(exciter: Exciter) -> WgProfile {
    WgProfile { id: "", name: "", exciter, ..WG_CLARINET }
}

fn blank_spectral() -> Profile {
    Profile { id: "", name: "", formants: [Formant { hz: 500.0, db: 0.0, octaves: 1.0 }; 3], ..CLARINET }
}

fn read_model(object: &Map<String, Value>, issues: &mut Vec<Issue>) -> Option<Model> {
    let tag = object.get("model")?;
    let kind = tag.get("type").and_then(Value::as_str).unwrap_or_default();
    let mut wrong = |path: &str, message: &str| issues.push(Issue { path: path.into(), message: message.into() });
    if tag.get("version").and_then(Value::as_u64) != Some(MODEL_VERSION) {
        wrong("model.version", "unsupported model version");
    }
    let sections: &[&str] = match kind {
        "spectral" | "waveguide" => &["parameters"],
        "hybrid" => &["parameters", "waveguide", "spectral"],
        "synth" => &["parameters", "layers", "modulation"],
        "ewi" => &["parameters", "patch"],
        _ => {
            wrong("model.type", "expected spectral, waveguide, hybrid, synth or ewi");
            return None;
        }
    };
    for key in object.keys().filter(|k| !TOP_KEYS.contains(&k.as_str()) && !sections.contains(&k.as_str())) {
        wrong(key, "unknown field");
    }
    let exciter = || {
        let name = tag.get("exciter").and_then(Value::as_str)?;
        EXCITERS.iter().find(|e| e.0 == name).map(|e| e.1)
    };
    Some(match kind {
        "spectral" => {
            let mut p = blank_spectral();
            read_section(object, "parameters", SPECTRAL_PARAMS, &mut p, issues);
            Model::Spectral(Box::new(p))
        }
        "waveguide" => {
            let exciter = exciter().unwrap_or_else(|| {
                wrong("model.exciter", "expected reed, doubleReed, jet, lips or bowed");
                Exciter::Reed
            });
            let mut p = blank_waveguide(exciter);
            read_section(object, "parameters", WAVEGUIDE_PARAMS, &mut p, issues);
            Model::Waveguide(Box::new(p))
        }
        "hybrid" => {
            let exciter = exciter().unwrap_or_else(|| {
                wrong("model.exciter", "expected reed, doubleReed, jet, lips or bowed");
                Exciter::Reed
            });
            let mut p: HybridProfile = HybridProfile {
                id: "",
                name: "",
                wg: blank_waveguide(exciter),
                sp: blank_spectral(),
                ..DW_MIDNIGHT_SAX
            };
            read_section(object, "parameters", HYBRID_PARAMS, &mut p, issues);
            read_section(object, "waveguide", WAVEGUIDE_PARAMS, &mut p.wg, issues);
            read_section(object, "spectral", SPECTRAL_PARAMS, &mut p.sp, issues);
            Model::Hybrid(Box::new(p))
        }
        "synth" => {
            let mut p =
                SynthProfile { layers: [Layer::OFF; LAYERS], routes: [Route::NONE; ROUTES], ..SynthProfile::INIT };
            read_section(object, "parameters", SYNTH_PARAMS, &mut p, issues);
            fn list<'a>(
                object: &'a Map<String, Value>,
                key: &str,
                most: usize,
                issues: &mut Vec<Issue>,
            ) -> Vec<Option<&'a Map<String, Value>>> {
                let found = object.get(key).and_then(Value::as_array).filter(|a| a.len() <= most);
                if found.is_none() {
                    issues.push(Issue { path: key.into(), message: format!("expected a list of at most {most}") });
                }
                found.map(|a| a.iter().map(Value::as_object).collect()).unwrap_or_default()
            }
            let nothing = Map::new();
            for (i, values) in list(object, "layers", LAYERS, issues).into_iter().enumerate() {
                let path = format!("layers[{i}]");
                let values = values.unwrap_or(&nothing);
                read_values(values, &path, LAYER_PARAMS, &mut p.layers[i], params::optional, issues);
            }
            for (i, values) in list(object, "modulation", ROUTES, issues).into_iter().enumerate() {
                let path = format!("modulation[{i}]");
                let optional = |key: &str| ROUTE_OPTIONAL.contains(&key);
                read_values(values.unwrap_or(&nothing), &path, ROUTE_PARAMS, &mut p.routes[i], optional, issues);
            }
            tidy(&mut p);
            Model::Synth(Box::new(p))
        }
        _ => {
            let bytes: Vec<u8> = object
                .get("patch")
                .and_then(Value::as_array)
                .filter(|a| a.len() == PATCH_LENGTH)
                .and_then(|a| a.iter().map(|b| b.as_u64().and_then(|b| u8::try_from(b).ok())).collect())
                .unwrap_or_default();
            let patch = match EwiPatch::from_bytes(&bytes) {
                Ok(patch) => Some(Box::new(patch)),
                Err(e) => {
                    wrong("patch", &format!("not an EWI patch: {e}"));
                    None
                }
            };
            let mut ext = SynthExt::NONE;
            read_section(object, "parameters", EXT_PARAMS, &mut ext, issues);
            Model::Ewi { patch, ext }
        }
    })
}

pub fn from_value(doc: Value) -> Result<SoundDocument, Error> {
    if doc.get("format").and_then(Value::as_str) != Some(FORMAT) {
        return Err(fail("format", format!("expected \"{FORMAT}\"")));
    }
    let doc = migrate(doc)?;
    let object = doc.as_object().ok_or_else(|| fail("", "expected an object"))?;
    let mut issues = Vec::new();
    let mut note = |path: &str, message: &str| issues.push(Issue { path: path.into(), message: message.into() });
    let text = |key: &str| object.get(key).and_then(Value::as_str).filter(|s| !s.is_empty() && s.len() <= 100);
    let id = text("id").unwrap_or_default().to_string();
    let name = text("name").unwrap_or_default().to_string();
    if name.is_empty() {
        note("name", "missing or too long");
    }
    let ref_note = object.get("refNote").and_then(Value::as_u64).filter(|&n| n <= 127);
    if ref_note.is_none() {
        note("refNote", "expected a note number 0..127");
    }
    let family = text("family").map(String::from);
    let mut about = About::default();
    for key in ["origin", "credits", "license"] {
        let Some(value) = object.get(key) else { continue };
        let set = value.as_str().ok_or_else(|| "expected a text".to_string()).and_then(|text| about.set(key, text));
        if let Err(e) = set {
            note(key, &e);
        }
    }
    if !object.contains_key("model") {
        note("model", "missing");
    }
    let model = read_model(object, &mut issues);
    if model.as_ref().is_some_and(|m| !valid_id(&id, m.kind())) {
        issues.push(Issue { path: "id".into(), message: ID_FORM.into() });
    }
    match (model, issues.is_empty()) {
        (Some(model), true) => {
            Ok(SoundDocument { id, name, family, ref_note: ref_note.unwrap_or(60) as u8, about, model })
        }
        _ => Err(Error(issues)),
    }
}

pub const ID_FORM: &str =
    "expected user:<lowercase letters, digits and dashes>, or the same behind the engine as in waveguide:flute";

/// A user's sound, or one of the set that comes with DigiWinds, whose id names the engine.
pub fn valid_id(id: &str, engine: EngineKind) -> bool {
    let slug = instrument_of(id);
    id.strip_prefix("user:").is_some_and(valid_slug) || (valid_slug(slug) && id == built_in_id(engine, slug))
}

pub fn valid_slug(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub fn load(path: &Path) -> Result<SoundDocument, Error> {
    let text = std::fs::read_to_string(path).map_err(|e| fail("", e.to_string()))?;
    parse(&text)
}

/// Writes atomically: a complete temporary file beside the target, then a rename. A failed or
/// interrupted save leaves the previous revision intact.
pub fn save(doc: &SoundDocument, path: &Path) -> std::io::Result<()> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = path.file_name().ok_or_else(|| std::io::Error::other("not a file name"))?;
    let temp = dir.join(format!(".{}.{}.tmp", name.to_string_lossy(), std::process::id()));
    let write = || {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(doc.to_json().as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&temp, path)
    };
    let result = write();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// Plays extreme pitches and pressures. Structural validation cannot prove a model stable.
pub fn exercise(model: &Model, sample_rate: f32) -> Result<(), Error> {
    let mut renderer = Renderer::new(sample_rate, Voice::prepare(model, sample_rate));
    for (key, pitch) in [(1u16, 0.0f32), (2, 36.0), (3, 72.0), (4, 108.0), (5, 127.0)] {
        for breath in [0.05f32, 1.0] {
            renderer.apply(Played::Breath(breath));
            renderer.apply(Played::KeyDown { key, pitch, velocity: None });
            for _ in 0..(sample_rate * 0.1) as usize {
                let [l, r] = renderer.next_frame();
                if l.abs() > 1.0 || r.abs() > 1.0 {
                    return Err(fail("parameters", format!("output exceeds full scale at note {pitch}")));
                }
            }
        }
        renderer.apply(Played::AllKeysUp);
    }
    if renderer.faults() > 0 {
        return Err(fail("parameters", "the model produced a value that is not finite"));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
