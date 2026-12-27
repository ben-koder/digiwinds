//! The one message protocol of the control surfaces, the same whether the sessions live in
//! `dw-sound` or inside a web page.
//!
//! State is owned here and published as named **signals** (`part1.sound`, `part1.settings`,
//! `part1.effects`, `part1.controller`, `part1.monitor`, `part1.input`, `part1.performance`,
//! `part1.preset`, `presets`, `takes`, `meters`, `library`, `demos`; from
//! `dw-sound` also `routing` and `routing.activity`). A client
//! keeps a copy of each and is told only about those that changed; a new connection starts with
//! all of them. Clients never hold the truth: they send commands.
//!
//! A command is a JSON object with a `type`. `part` (from 1) picks a part; with `revision` a
//! change is refused if the sound has changed since that revision.
//!
//! * `instrument` with `id` (a sound of the `library`, an instrument or an engine), or with `engine`
//!   and `model` as in the `sound` signal; `engine` with `id`; `program` with `value`
//! * `volume`, `breathFloor` with `value`; `octave`, `switchAtRest`, `autoAudition` with `on`
//! * `effects.set` with `values` (`{roomMix: 40}`)
//! * `tuning.set` with `values` (`{a4: 415, temperament: "meantone", root: 2}`)
//! * `controller.set` with `values` (`{breathMax: 118}`), `controller.calibrate` (goes on to the next
//!   step: rest, play, done), `controller.cancel`, `monitor.clear`
//! * `record` with `on`; `take.play` with `name` (else the newest), `take.stop`, and `take.get` with
//!   `name`, answered with the take's text as the acknowledgement's `value`
//! * `demo.play` with `id` (one of the signal `demos`): a piece with its band, the lead played by the
//!   part's sound; `take.stop` ends it; `demo.band` with `value`, how loud the band is
//! * `key.press` with `note` and `loudness` (0 to 100), `key.shape` with `loudness`, `key.release`
//!   with `note`: a simulated player plays them, slurring from key to key
//! * `switchNow`, `cancelSwitch`, `audition`, `midi` with `data`, `reset` (panic, all parts)
//! * `design.open` (with `id`, else the selected sound), `design.set` with `values`
//!   (`{key: number}`), `design.hear` with `side` (`draft` or `original`), `design.name` with
//!   `name`, `design.about` with `values` (`{credits: "…"}`; also `origin`, `license`), `design.load` with `document`, `design.revert`, `design.close`
//! * `preset.use` with `id`, `preset.next`, `preset.previous`; `preset.capture` makes one of what is set
//!   now (with a `name`, and `keep`, the settings it holds) and answers its id; `preset.update` with
//!   `id` gives it the values of now, `preset.keep` with `id`, `setting` and `on` takes one setting in
//!   or makes it `*`; `preset.edit` with `id` and `values` (`name`, `key`, `midi`), `preset.step` with
//!   `midi` and `forward`, `preset.learn` with `id` (a preset's, `next`, `previous` or null): the next
//!   MIDI button is for it; `preset.move` with `id` and `to`, `preset.remove` with `id`,
//!   `preset.restore`; `presets.load` with a `document` (see [`crate::presets`])
//! * `routing.set` with `routing` (see [`crate::routing`]), and with `revision` of the `routing` signal

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use digiwinds_core::perform::Temperament;
use digiwinds_core::{EngineKind, FX_PRESETS};
use serde_json::{json, Map, Value};

use crate::library::Origin;
use crate::session::{controller_choices, Session, DRAFT};
use crate::take::{fx_from_value, fx_to_value, tuning_from_value, tuning_to_value};

pub type Shared = Arc<Mutex<Session>>;

pub fn lock(session: &Shared) -> MutexGuard<'_, Session> {
    session.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Carries out a command. Few have something to answer; for the rest the value is null.
pub fn apply(parts: &[Shared], msg: &Value) -> Result<Value, String> {
    let kind = msg["type"].as_str().ok_or("a message needs a type")?;
    let part = msg["part"].as_u64().unwrap_or(1);
    let session = usize::try_from(part).ok().and_then(|p| p.checked_sub(1)).and_then(|i| parts.get(i));
    let session = session.ok_or_else(|| format!("no part {part}"))?;
    // Panic reaches every part and waits for nothing.
    if kind == "reset" {
        parts.iter().for_each(|s| lock(s).panic());
        return Ok(Value::Null);
    }
    let byte = |v: &Value| v.as_u64().filter(|v| *v < 256).map(|v| v as u8);
    let percent = || byte(&msg["value"]).filter(|v| *v <= 100).ok_or("value must be 0 to 100");
    let loudness = || {
        let loudness = msg["loudness"].as_f64().filter(|l| (0.0..=100.0).contains(l));
        loudness.map(|l| l as f32 / 100.0).ok_or("loudness must be 0 to 100")
    };
    let preset = || msg["id"].as_str().ok_or("id must be a preset's");
    let on = || msg["on"].as_bool().ok_or("on must be true or false");
    if kind == "take.get" {
        let shelf = lock(session).shelf();
        let shelf = shelf.lock().unwrap_or_else(PoisonError::into_inner);
        return shelf.text(msg["name"].as_str().ok_or("take.get needs a name")?).map(Value::from);
    }
    // One lock from the check to the change: no other client gets in between.
    let mut session = lock(session);
    if !msg["revision"].is_null() && msg["revision"].as_u64() != Some(session.snapshot().revision) {
        return Err("the sound was changed in the meantime".into());
    }
    match kind {
        "instrument" if msg["model"].is_string() => {
            let engine = msg["engine"].as_str().and_then(EngineKind::from_id).ok_or("engine must be an engine")?;
            session.select(Some(engine), msg["model"].as_str(), None).map(drop)
        }
        "instrument" => session.select_id(msg["id"].as_str().unwrap_or("")).map(drop),
        "engine" => {
            let id = msg["id"].as_str().unwrap_or("");
            let engine = EngineKind::from_id(id).ok_or_else(|| format!("{id} is not an engine"))?;
            session.select(Some(engine), None, None).map(drop)
        }
        "program" => session.set_program(byte(&msg["value"]).ok_or("value must be a program number")?).map(drop),
        "breathFloor" => session.set_floor(percent()?),
        "volume" => session.set_volume(percent()?),
        "octave" => session.set_octave(on()?),
        "switchAtRest" => {
            session.set_switch_at_rest(on()?);
            Ok(())
        }
        "autoAudition" => {
            session.set_auto_audition(on()?);
            Ok(())
        }
        "record" => session.record(on()?),
        "take.play" => session.play_take(msg["name"].as_str()),
        "take.stop" => session.stop_playing(),
        "demo.play" => session.play_piece(msg["id"].as_str().unwrap_or("")),
        "demo.band" => session.set_band(percent()?),
        "key.press" => {
            let note = byte(&msg["note"]).filter(|n| *n < 128).ok_or("note must be a note number")?;
            session.press(note, loudness()?)
        }
        "key.shape" => session.shape(loudness()?),
        "key.release" => session.release(byte(&msg["note"]).ok_or("note must be a note number")?),
        "effects.set" => {
            let mut all = fx_to_value(&session.snapshot().setup.fx);
            for (key, value) in msg["values"].as_object().ok_or("effects.set needs values")? {
                *all.get_mut(key).ok_or_else(|| format!("no effect setting {key}"))? = value.clone();
            }
            session.set_fx(fx_from_value(all)?)
        }
        "tuning.set" => {
            let mut all = tuning_to_value(&session.snapshot().setup.tuning);
            for (key, value) in msg["values"].as_object().ok_or("tuning.set needs values")? {
                *all.get_mut(key).ok_or_else(|| format!("no tuning setting {key}"))? = value.clone();
            }
            session.set_tuning(tuning_from_value(all)?)
        }
        "controller.set" => session.change_controller(msg["values"].as_object().ok_or("controller.set needs values")?),
        "controller.calibrate" => session.calibrate(),
        "controller.cancel" => {
            session.cancel_calibration();
            Ok(())
        }
        "monitor.clear" => {
            session.clear_monitor();
            Ok(())
        }
        "switchNow" => session.switch_now(),
        "cancelSwitch" => session.cancel_switch(),
        "audition" => session.audition(),
        "design.open" => session.design_open(msg["id"].as_str()),
        "design.set" => {
            let values = msg["values"].as_object().ok_or("design.set needs values")?;
            let values: Vec<(&str, f32)> = values
                .iter()
                .map(|(k, v)| {
                    v.as_f64().map(|v| (k.as_str(), v as f32)).ok_or_else(|| format!("{k}: expected a number"))
                })
                .collect::<Result<_, _>>()?;
            session.design_set(&values)
        }
        "design.hear" => match msg["side"].as_str() {
            Some("draft") => session.design_hear(true),
            Some("original") => session.design_hear(false),
            _ => Err("side must be draft or original".into()),
        },
        "design.name" => session.design_name(msg["name"].as_str().unwrap_or("")),
        "design.about" => {
            let values = msg["values"].as_object().ok_or("design.about needs values")?;
            let values: Vec<(&str, &str)> = values
                .iter()
                .map(|(k, v)| v.as_str().map(|v| (k.as_str(), v)).ok_or_else(|| format!("{k}: expected a text")))
                .collect::<Result<_, _>>()?;
            session.design_about(&values)
        }
        "design.load" => session.design_load(msg["document"].clone()),
        "design.revert" => session.design_revert(),
        "design.close" => session.design_close(),
        "preset.use" => session.use_preset(preset()?),
        "preset.next" => session.step_preset(1),
        "preset.previous" => session.step_preset(-1),
        "preset.capture" => {
            let keep: Option<Vec<&str>> = msg["keep"].as_array().map(|k| k.iter().filter_map(Value::as_str).collect());
            return session.capture_preset(msg["name"].as_str(), keep.as_deref()).map(Value::from);
        }
        "preset.update" => session.update_preset(preset()?),
        "preset.keep" => session.keep_in_preset(preset()?, msg["setting"].as_str().unwrap_or(""), on()?),
        kind if kind.starts_with("preset") => {
            let presets = session.presets();
            let mut presets = presets.lock().unwrap_or_else(PoisonError::into_inner);
            match kind {
                "preset.edit" => presets.edit(preset()?, msg["values"].as_object().ok_or("preset.edit needs values")?),
                "preset.step" => presets.set_step(msg["forward"].as_bool().unwrap_or(true), &msg["midi"]),
                "preset.learn" => presets.learn(msg["id"].as_str()),
                "preset.move" => {
                    let to = msg["to"].as_u64().ok_or("to must be a place in the list")?;
                    presets.move_to(preset()?, to as usize)
                }
                "preset.remove" => presets.remove(preset()?),
                "preset.restore" => presets.restore(),
                "presets.load" => presets.load(&msg["document"]),
                other => Err(format!("unknown message type {other}")),
            }
        }
        "midi" => {
            let data = msg["data"].as_array().ok_or("midi needs data")?;
            let at = |i: usize| data.get(i).and_then(byte).map_or(0, u32::from);
            if !(0x80..0xf0).contains(&at(0)) {
                return Err("only channel messages are accepted".into());
            }
            session.midi(at(0) | (at(1) & 0x7f) << 8 | (at(2) & 0x7f) << 16)
        }
        other => Err(format!("unknown message type {other}")),
    }
    .map(|()| Value::Null)
}

/// Signals by name.
pub type Signals = Vec<(String, Value)>;

/// The signals of every part, after the `host`'s own: `meters` as it measures them, and what else it
/// has to tell.
pub fn signals(parts: &[Shared], host: Signals) -> Signals {
    let mut out = host;
    if let Some(first) = parts.first() {
        let shelf = lock(first).shelf();
        let takes = shelf.lock().unwrap_or_else(PoisonError::into_inner).list();
        out.push(("takes".to_string(), takes));
    }
    for (i, session) in parts.iter().enumerate() {
        let session = lock(session);
        let snapshot = session.snapshot();
        let setup = &snapshot.setup;
        let part = i + 1;
        out.push((
            format!("part{part}.sound"),
            json!({
                "instrument": session.sound().id,
                "engine": setup.engine.id(),
                "model": setup.instrument,
                "name": session.sound().name,
                "title": session.library().title(session.sound()),
                "about": session.sound().about.to_value(),
                "program": setup.program,
                "revision": snapshot.revision,
                "pending": snapshot.pending,
            }),
        ));
        out.push((format!("part{part}.preset"), session.preset_view()));
        out.push((format!("part{part}.design"), session.design_view()));
        out.push((format!("part{part}.effects"), fx_to_value(&setup.fx)));
        out.push((format!("part{part}.controller"), session.controller_view()));
        out.push((format!("part{part}.monitor"), json!(session.monitor())));
        out.push((format!("part{part}.input"), json!({ "breath": session.breath(), "note": session.held() })));
        let performance = session
            .performing()
            .map(|p| json!({ "id": p.id, "at": p.at_s as u32, "seconds": p.seconds as u32, "yours": p.yours }));
        out.push((format!("part{part}.performance"), performance.into()));
        out.push((
            format!("part{part}.settings"),
            json!({
                "volume": setup.volume,
                "band": setup.band,
                "breathFloor": setup.floor,
                "octave": setup.octave,
                "switchAtRest": setup.switch_at_rest,
                "autoAudition": setup.auto_audition,
                "tuning": tuning_to_value(&setup.tuning),
                "recording": snapshot.recording,
                "playing": snapshot.playing,
            }),
        ));
    }
    out
}

/// Everything that can be selected, each instrument followed by its versions (those with the same
/// `family` in the same engine). It does not change while a session lives.
pub fn library_signal(session: &Shared) -> Value {
    let session = lock(session);
    let library = session.library();
    library
        .listed()
        .into_iter()
        .filter(|s| s.id != DRAFT)
        .map(|s| {
            let program = matches!(s.origin, Origin::Bank(_));
            json!({
                "id": s.id,
                "name": s.name,
                "title": library.title(s),
                "engine": s.engine().id(),
                "model": s.instrument,
                "family": s.family(),
                "version": s.family.is_some(),
                "program": program,
            })
        })
        .collect()
}

fn temperaments() -> Value {
    Temperament::ALL.iter().map(|t| json!({ "id": t.id(), "name": t.label() })).collect()
}

fn effect_presets() -> Value {
    FX_PRESETS.iter().map(|p| json!({ "name": p.name, "values": fx_to_value(&p.params) })).collect()
}

/// What one client has been told.
#[derive(Debug, Default)]
pub struct Projection {
    sent: BTreeMap<String, Value>,
    /// The revision of the presets it knows.
    presets: Option<u64>,
}

impl Projection {
    /// The message that brings the client up to date, if anything changed.
    pub fn update(&mut self, parts: &[Shared], host: Signals) -> Option<Value> {
        let mut current = signals(parts, host);
        // A part that is no longer there: its signals become null.
        let gone = |name: &&String| name.starts_with("part") && !current.iter().any(|(n, _)| n == *name);
        let gone: Vec<String> = self.sent.keys().filter(gone).cloned().collect();
        current.extend(gone.into_iter().map(|name| (name, Value::Null)));
        if !self.sent.contains_key("library") {
            current.extend(parts.first().map(|p| ("library".to_string(), library_signal(p))));
            current.push(("controllerChoices".to_string(), controller_choices()));
            current.push(("demos".to_string(), crate::demo::list()));
            current.push(("effectPresets".to_string(), effect_presets()));
            current.push(("temperaments".to_string(), temperaments()));
        }
        // They are many words that seldom change.
        if let Some(first) = parts.first() {
            let session = lock(first);
            let presets = session.presets();
            let presets = presets.lock().unwrap_or_else(PoisonError::into_inner);
            if self.presets != Some(presets.revision()) {
                self.presets = Some(presets.revision());
                current.push(("presets".to_string(), presets.view(session.library())));
            }
        }
        let mut changed = Map::new();
        for (name, value) in current {
            if self.sent.get(&name) != Some(&value) {
                self.sent.insert(name.clone(), value.clone());
                changed.insert(name, value);
            }
        }
        (!changed.is_empty()).then(|| json!({ "type": "state", "signals": changed }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Library;
    use crate::session::Setup;

    #[test]
    fn a_client_is_told_everything_once_and_then_only_what_changed() {
        let setup = Setup { engine: EngineKind::Spectral, instrument: "flute".into(), ..Setup::default() };
        let (session, _stage, _) = Session::new(Library::factory(), setup, 48_000.0);
        let parts = [Arc::new(Mutex::new(session))];
        let mut client = Projection::default();
        let names = |v: Value| v["signals"].as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        let host = || vec![("meters".to_string(), json!({}))];
        let all = client.update(&parts, host()).unwrap();
        assert_eq!(
            names(all),
            [
                "controllerChoices",
                "demos",
                "effectPresets",
                "library",
                "meters",
                "part1.controller",
                "part1.design",
                "part1.effects",
                "part1.input",
                "part1.monitor",
                "part1.performance",
                "part1.preset",
                "part1.settings",
                "part1.sound",
                "presets",
                "takes",
                "temperaments"
            ]
        );
        assert_eq!(client.update(&parts, host()), None);
        apply(&parts, &json!({ "type": "volume", "value": 30 })).unwrap();
        assert_eq!(names(client.update(&parts, host()).unwrap()), ["part1.preset", "part1.settings"]);
        // The presets are told when they change, and not with every setting.
        let made = apply(&parts, &json!({ "type": "preset.capture", "name": "Mine", "keep": ["sound"] })).unwrap();
        let told = client.update(&parts, host()).unwrap();
        assert_eq!(told["signals"]["part1.preset"]["id"], made);
        assert_eq!(told["signals"]["presets"]["presets"][8]["texts"]["sound"], "Flute");
        for wrong in [json!({ "type": "preset.use", "id": "none" }), json!({ "type": "preset.edit", "id": made })] {
            assert!(apply(&parts, &wrong).is_err());
        }
        // A part that is taken away is told once.
        let gone = client.update(&[], host()).unwrap();
        assert!(gone["signals"]["part1.sound"].is_null() && gone["signals"].get("library").is_none());
        assert_eq!(client.update(&[], host()), None);
        assert!(apply(&parts, &json!({ "type": "volume", "value": 30, "part": 2 })).is_err());
    }

    #[test]
    fn controller_settings_change_by_name() {
        let (session, _stage, _) = Session::new(Library::factory(), Setup::default(), 48_000.0);
        let parts = [Arc::new(Mutex::new(session))];
        let set = |values: Value| apply(&parts, &json!({ "type": "controller.set", "values": values }));
        set(json!({ "breathMax": 110, "breathCurve": -20 })).unwrap();
        set(json!({ "profile": "aerophone" })).unwrap();
        let view = lock(&parts[0]).controller_view();
        let of = |key: &str| view["settings"][key].clone();
        assert_eq!((of("breathMax"), of("breathCurve"), of("glideMode")), (json!(110), json!(-20), json!("off")));
        assert_eq!(view["breathCurve"][110], 100.0);
        let every = controller_choices();
        assert_eq!(every["profile"][3], json!({ "id": "aerophone", "name": "Roland Aerophone" }));
        for bad in [json!({ "breath": 1 }), json!({ "breathMax": "loud" }), json!({ "profile": "kazoo" })] {
            assert!(set(bad).is_err());
        }
        apply(&parts, &json!({ "type": "effects.set", "values": { "mode": "custom", "roomMix": 40 } })).unwrap();
        assert_eq!(lock(&parts[0]).snapshot().setup.fx.room_mix, 40);
        apply(&parts, &json!({ "type": "tuning.set", "values": { "a4": 415, "temperament": "vallotti" } })).unwrap();
        assert_eq!(lock(&parts[0]).snapshot().setup.tuning.a4, 415);
        for wrong in [json!({ "temperament": "wrong" }), json!({ "pitch": 415 })] {
            assert!(apply(&parts, &json!({ "type": "tuning.set", "values": wrong })).is_err());
        }
    }
}
