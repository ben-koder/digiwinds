//! Using presets, and making them from what is set now.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use digiwinds_core::synth::ControllerConfig;
use serde_json::{json, Value};

use super::{Session, DRAFT};
use crate::presets::{Act, Bend, Glide, Presets, Settings, SETTINGS, USUAL};

pub(super) struct Used {
    presets: Arc<Mutex<Presets>>,
    /// The preset used last.
    last: Option<String>,
    /// What comes with a sound that is waiting for the player to rest, and the sound's revision.
    waiting: Option<(u64, Settings)>,
    /// The MIDI buttons that are pressed.
    down: u128,
    notices: Vec<String>,
}

impl Default for Used {
    fn default() -> Self {
        let presets = Arc::new(Mutex::new(Presets::starters()));
        Self { presets, last: None, waiting: None, down: 0, notices: Vec::new() }
    }
}

fn lock(presets: &Mutex<Presets>) -> MutexGuard<'_, Presets> {
    presets.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Session {
    /// The presets at hand. Several parts of one host share them.
    pub fn presets(&self) -> Arc<Mutex<Presets>> {
        self.used.presets.clone()
    }

    pub fn share_presets(&mut self, presets: Arc<Mutex<Presets>>) {
        self.used.presets = presets;
    }

    /// Everything a preset can hold, as it is now. A draft is no sound to come back to.
    pub fn captured(&self) -> Settings {
        let setup = &self.setup;
        let config = &setup.controller;
        Settings {
            sound: Some(self.sound().id.clone()).filter(|id| id != DRAFT),
            effects: Some(setup.fx),
            glide: Some(Glide { mode: config.glide_mode, scale: config.glide_scale }),
            bend: Some(Bend { enabled: config.bend_enabled, range: config.bend_range_override }),
            tuning: Some(setup.tuning),
            volume: Some(setup.volume),
            octave: Some(setup.octave),
        }
    }

    /// The preset takes effect: at once, or with its sound once the player rests, if that is set.
    pub fn use_preset(&mut self, id: &str) -> Result<(), String> {
        let preset = lock(&self.used.presets).get(id).cloned().ok_or_else(|| format!("there is no preset {id}"))?;
        if let Some(sound) = &preset.settings.sound {
            let found = self.library.find(sound).map(|(_, s)| (s.engine(), s.instrument.clone()));
            let (engine, instrument) =
                found.ok_or_else(|| format!("\"{}\" needs the sound {sound}, which is not here", preset.name))?;
            self.select(Some(engine), Some(&instrument), None)?;
        }
        let waits = preset.settings.sound.is_some() && self.setup.switch_at_rest && self.active != self.revision;
        if waits {
            self.used.waiting = Some((self.revision, preset.settings));
        } else {
            self.set_all(&preset.settings)?;
            // What was just set is not undone by a sound that still waits.
            match &mut self.used.waiting {
                Some((_, waiting)) if preset.settings.sound.is_none() => {
                    for (name, _) in SETTINGS.iter().filter(|(name, _)| preset.settings.has(name)) {
                        waiting.take(name, &Settings::default())?;
                    }
                }
                waiting => *waiting = None,
            }
        }
        self.used.last = Some(preset.id);
        Ok(())
    }

    /// Everything but the sound.
    fn set_all(&mut self, to: &Settings) -> Result<(), String> {
        if let Some(fx) = to.effects {
            self.set_fx(fx)?;
        }
        let mut config: ControllerConfig = self.setup.controller;
        if let Some(glide) = to.glide {
            (config.glide_mode, config.glide_scale) = (glide.mode, glide.scale);
        }
        if let Some(bend) = to.bend {
            (config.bend_enabled, config.bend_range_override) = (bend.enabled, bend.range);
        }
        if config != self.setup.controller {
            self.set_controller(config)?;
        }
        to.tuning.map_or(Ok(()), |tuning| self.set_tuning(tuning))?;
        to.volume.map_or(Ok(()), |volume| self.set_volume(volume))?;
        to.octave.map_or(Ok(()), |on| self.set_octave(on))
    }

    /// The preset after the one used last (or before it).
    pub fn step_preset(&mut self, step: i32) -> Result<(), String> {
        let next = lock(&self.used.presets).step(self.used.last.as_deref(), step).map(|p| p.id.clone());
        self.use_preset(&next.ok_or("there are no presets yet")?)
    }

    /// Makes a preset of what is set now: of `keep`, else of the usual settings. Returns its id.
    pub fn capture_preset(&mut self, name: Option<&str>, keep: Option<&[&str]>) -> Result<String, String> {
        let settings = self.captured().only(keep.unwrap_or(&USUAL).iter().copied())?;
        let named = name.map(str::trim).filter(|name| !name.is_empty()).map(str::to_string);
        let name = named.unwrap_or_else(|| match settings.sound {
            Some(_) => self.library.title(self.sound()),
            None => "Preset".into(),
        });
        let id = lock(&self.used.presets).add(name, settings)?;
        self.used.last = Some(id.clone());
        Ok(id)
    }

    /// The values of the preset's settings become those of now.
    pub fn update_preset(&mut self, id: &str) -> Result<(), String> {
        lock(&self.used.presets).update(id, &self.captured())?;
        self.used.last = Some(id.into());
        Ok(())
    }

    /// The setting becomes part of the preset, with its value now, or `*`.
    pub fn keep_in_preset(&mut self, id: &str, setting: &str, on: bool) -> Result<(), String> {
        let now = on.then(|| self.captured());
        lock(&self.used.presets).keep(id, setting, now.as_ref())
    }

    /// The preset used last, whether something was changed since, and what is set now in words.
    pub fn preset_view(&self) -> Value {
        let now = self.captured();
        let presets = lock(&self.used.presets);
        let last = self.used.last.as_deref().and_then(|id| presets.get(id));
        let changed = last.is_some_and(|p| self.used.waiting.is_none() && !p.settings.agrees(&now));
        let mut texts = now.texts(&self.library);
        if now.sound.is_none() {
            texts["sound"] = self.library.title(self.sound()).into();
        }
        json!({ "id": last.map(|p| &p.id), "changed": changed, "now": texts })
    }

    /// The sound of this revision plays now: what was waiting with it follows.
    pub(super) fn sound_arrived(&mut self, revision: u64) {
        let Some((wanted, settings)) = self.used.waiting.take_if(|(wanted, _)| *wanted <= revision) else { return };
        // Another sound may have been chosen instead.
        if wanted == revision {
            if let Err(e) = self.set_all(&settings) {
                self.used.notices.push(e);
            }
        }
    }

    pub(super) fn sound_cancelled(&mut self) {
        if self.used.waiting.take().is_some() {
            self.used.last = None;
        }
    }

    /// A channel message that may be a preset's button. The player's messages come here by
    /// themselves; a host hands in what no part plays, such as a pedal's.
    pub fn press_button(&mut self, msg: u32) {
        let act = lock(&self.used.presets).hear(msg, &mut self.used.down);
        let done = match act {
            None => Ok(()),
            Some(Act::Use(id)) => self.use_preset(&id),
            Some(Act::Step(step)) => self.step_preset(step),
            Some(Act::Learnt(text)) => {
                self.used.notices.push(text);
                Ok(())
            }
        };
        if let Err(e) = done {
            self.used.notices.push(e);
        }
    }

    pub(super) fn preset_notices(&mut self) -> Vec<String> {
        std::mem::take(&mut self.used.notices)
    }
}
