//! The sound being designed: a draft beside the original it started from. The draft is played as
//! a loaded sound, so it can be tried live and compared with the original; built-in sounds are
//! never changed.

use serde_json::{json, Value};

use super::Session;
use crate::document::{self, SoundDocument};
use crate::library::{Origin, Sound};

/// The library id of the draft.
pub const DRAFT: &str = "user:draft";

#[derive(Debug, Clone)]
pub(super) struct Design {
    pub(super) original: Sound,
    draft: SoundDocument,
    /// The signal, without what is heard; rebuilt on every change.
    view: Value,
}

impl Design {
    fn new(original: Sound, draft: SoundDocument) -> Self {
        let mut design = Self { original, draft, view: Value::Null };
        design.show();
        design
    }

    fn sound(&self) -> Sound {
        // A file origin, so that takes carry the draft with them.
        Sound { instrument: DRAFT.into(), ..self.draft.clone().into_sound(Origin::File(Default::default())) }
    }

    fn show(&mut self) {
        let before: Vec<_> = document::parameters(&self.original.model);
        let mut changed = 0;
        let parameters: Vec<Value> = document::parameters(&self.draft.model)
            .into_iter()
            .map(|p| {
                let original = before.iter().find(|b| b.key == p.key).map_or(p.value, |b| b.value);
                changed += usize::from(original != p.value);
                json!({
                    "key": p.key,
                    "group": p.group,
                    "unit": p.unit,
                    "min": p.min,
                    "max": p.max,
                    "log": p.log,
                    "integer": p.integer,
                    "appliesWith": p.applies_with,
                    "choices": p.choices,
                    "value": p.value,
                    "original": original,
                })
            })
            .collect();
        // As it is saved: under an id made from its name.
        let export = SoundDocument { id: format!("user:{}", slug(&self.draft.name)), ..self.draft.clone() };
        self.view = json!({
            "original": { "id": self.original.id, "name": self.original.name },
            "name": self.draft.name,
            "changed": changed,
            "parameters": parameters,
            "about": self.draft.about.to_value(),
            "document": export.to_value(),
        });
    }
}

fn slug(name: &str) -> String {
    let words: Vec<String> = name
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(String::from)
        .collect();
    let slug: String = words.join("-").chars().take(64).collect();
    if slug.is_empty() {
        "sound".into()
    } else {
        slug
    }
}

impl Session {
    /// Starts designing from a sound, by default the one selected.
    pub fn design_open(&mut self, id: Option<&str>) -> Result<(), String> {
        let original = match id {
            Some(id) if id != DRAFT => self.library.find(id).ok_or_else(|| format!("no sound {id}"))?.1.clone(),
            _ => match &self.design {
                Some(design) if self.setup.instrument == DRAFT => design.original.clone(),
                _ => self.sound().clone(),
            },
        };
        let name = format!("{} draft", original.name.trim());
        let draft = SoundDocument::copy_of(&original, DRAFT, &name).map_err(|e| e.to_string())?;
        self.start(Design::new(original, draft))
    }

    /// Takes a saved document as the draft. The original stays if it is of the same kind.
    pub fn design_load(&mut self, saved: Value) -> Result<(), String> {
        let draft = document::from_value(saved).map_err(|e| e.to_string())?;
        let draft = SoundDocument { id: DRAFT.into(), ..draft };
        let original = match &self.design {
            Some(d) if d.original.engine() == draft.model.kind() => d.original.clone(),
            _ => draft.clone().into_sound(Origin::Factory),
        };
        self.start(Design::new(original, draft))
    }

    fn start(&mut self, design: Design) -> Result<(), String> {
        self.library.add(design.sound());
        self.design = Some(design);
        self.design_hear(true)
    }

    fn design_ref(&self) -> Result<&Design, String> {
        self.design.as_ref().ok_or_else(|| "no sound is being designed".into())
    }

    /// Changes parameters of the draft: all of them, or none.
    pub fn design_set(&mut self, values: &[(&str, f32)]) -> Result<(), String> {
        let mut next = self.design_ref()?.clone();
        for &(key, value) in values {
            document::set_parameter(&mut next.draft.model, key, value).map_err(|e| e.to_string())?;
            if key.ends_with("ref_note") {
                next.draft.ref_note = value as u8;
            }
        }
        self.apply_design(next)
    }

    pub fn design_name(&mut self, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() || name.len() > 100 {
            return Err("a name has 1 to 100 characters".into());
        }
        let mut next = self.design_ref()?.clone();
        next.draft.name = name.into();
        self.apply_design(next)
    }

    /// Fills in where the draft comes from, who made it and its licence; an empty text clears one.
    pub fn design_about(&mut self, values: &[(&str, &str)]) -> Result<(), String> {
        let mut next = self.design_ref()?.clone();
        for (key, text) in values {
            next.draft.about.set(key, text)?;
        }
        self.apply_design(next)
    }

    /// Puts every parameter back to the original's.
    pub fn design_revert(&mut self) -> Result<(), String> {
        let mut next = self.design_ref()?.clone();
        next.draft.model = next.original.model.clone();
        next.draft.ref_note = next.original.ref_note;
        self.apply_design(next)
    }

    fn apply_design(&mut self, mut next: Design) -> Result<(), String> {
        next.show();
        self.library.add(next.sound());
        let previous = self.design.replace(next);
        if self.setup.instrument != DRAFT {
            return Ok(());
        }
        self.design_hear(true).inspect_err(|_| {
            if let Some(previous) = previous {
                self.library.add(previous.sound());
                self.design = Some(previous);
            }
        })
    }

    /// Plays the draft, or the original for comparison.
    pub fn design_hear(&mut self, draft: bool) -> Result<(), String> {
        let design = self.design_ref()?;
        let (engine, instrument) = if draft {
            (design.draft.model.kind(), DRAFT.to_string())
        } else {
            (design.original.engine(), design.original.instrument.clone())
        };
        if self.library.of(engine, &instrument).is_none() {
            return Err("the original is not in the library".into());
        }
        self.select(Some(engine), Some(&instrument), None).map(drop)
    }

    pub fn design_close(&mut self) -> Result<(), String> {
        if self.setup.instrument == DRAFT {
            // An original that was only ever a document cannot be selected again.
            if self.design_hear(false).is_err() {
                self.select(None, Some(super::DEFAULT_PRESET), None)?;
            }
        }
        self.design = None;
        Ok(())
    }

    /// The `design` signal: `null` when nothing is being designed.
    pub fn design_view(&self) -> Value {
        let Some(design) = &self.design else { return Value::Null };
        let heard = if self.setup.instrument == DRAFT {
            "draft"
        } else if self.sound().id == design.original.id {
            "original"
        } else {
            "other"
        };
        let mut view = design.view.clone();
        view["heard"] = heard.into();
        view
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Library;
    use crate::session::{Outcome, Setup};
    use digiwinds_core::EngineKind;

    #[test]
    fn a_draft_is_edited_compared_and_leaves_the_original_alone() {
        // An EWI sound: the draft below changes the bytes of its patch.
        let setup = Setup { engine: EngineKind::Ewi, instrument: "dw-lyric-reed".into(), ..Setup::default() };
        let (mut session, mut stage, _) = Session::new(Library::factory(), setup, 48_000.0);
        session.design_open(None).unwrap();
        stage.begin_callback();
        stage.render(&mut [0.0; 64], &mut [0.0; 64]);
        // What is remembered for the next start is the original, not the draft.
        let remembered = session.tick().into_iter().find_map(|o| match o {
            Outcome::Persist(setup) => Some(setup.instrument),
            _ => None,
        });
        assert_eq!(remembered.as_deref(), Some("dw-lyric-reed"));
        assert_eq!(session.snapshot().setup.instrument, DRAFT);
        let before = session.design_view();
        assert_eq!((before["changed"].as_u64(), before["heard"].as_str()), (Some(0), Some("draft")));
        session.design_set(&[("patch.osc_filter1.freq", 3.0), ("patch.osc1.level", 5.0)]).unwrap();
        assert!(session.design_set(&[("patch.osc1.level", 9.0), ("nothing", 1.0)]).is_err());
        let after = session.design_view();
        assert_eq!(after["changed"], 2);
        assert!(after["document"]["id"].as_str().unwrap().ends_with("-draft"));
        assert!(document::from_value(after["document"].clone()).is_ok());
        assert_eq!(after["about"], json!({ "origin": "DigiWinds sound ewi:dw-lyric-reed" }));
        session.design_about(&[("credits", " A. Player "), ("license", "CC-BY-4.0"), ("origin", "")]).unwrap();
        assert!(session.design_about(&[("author", "A. Player")]).is_err());
        let after = session.design_view();
        assert_eq!(after["about"], json!({ "credits": "A. Player", "license": "CC-BY-4.0" }));
        assert_eq!(after["document"]["credits"], "A. Player");
        session.design_hear(false).unwrap();
        assert_eq!(session.design_view()["heard"], "original");
        session.design_close().unwrap();
        assert_eq!(session.snapshot().setup.instrument, "dw-lyric-reed");
        assert_eq!(session.design_view(), Value::Null);
    }

    #[test]
    fn every_engine_can_be_designed() {
        for id in ["flute", "waveguide:flute", "hybrid:dw-gypsy-violin", "ewi:dw-cinema-brass"] {
            let (mut session, _stage, _) = Session::new(Library::factory(), Setup::default(), 48_000.0);
            session.design_open(Some(id)).unwrap();
            let view = session.design_view();
            assert!(view["parameters"].as_array().unwrap().len() > 20, "{id}");
            // Every value the editor shows can be set as it stands.
            for p in view["parameters"].as_array().unwrap() {
                let (key, value) = (p["key"].as_str().unwrap(), p["value"].as_f64().unwrap() as f32);
                let (lo, hi) = (p["min"].as_f64().unwrap() as f32, p["max"].as_f64().unwrap() as f32);
                if (lo..=hi).contains(&value) {
                    session.design_set(&[(key, value)]).unwrap_or_else(|e| panic!("{id} {key}: {e}"));
                }
            }
            assert_eq!(session.design_view()["changed"], 0, "{id}");
        }
    }
}
