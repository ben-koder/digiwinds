//! The controller: its settings, what it sends, and measuring how its player uses it.

use std::sync::PoisonError;

use digiwinds_core::synth::{
    BendSource, BreathSource, ControllerConfig, ControllerProfile, GlideMode, MIN_BREATH_SPAN,
};
use serde_json::{json, Map, Value};

use super::Session;
use crate::monitor::{Heard, Monitor, Row};
use crate::take::{controller_from_value, controller_to_value};

/// Full deflection of a pitch bend.
const BEND_SCALE: f32 = 8192.0;
/// A bend this far (percent) was meant.
const MEANT_BEND: f32 = 15.0;
/// Room above the idle breath seen: a few seconds of rest do not show its highest value.
const IDLE_MARGIN: u8 = 2;

/// How the guided calibration is going.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Calibration {
    /// The player rests: what arrives now is idle breath and bend.
    Rest(Seen),
    /// The player uses the whole range.
    Play { idle: Seen, played: Seen },
}

/// The range of values that arrived; `None` until something did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Seen {
    breath_high: Option<u8>,
    bend: Option<(i32, i32)>,
}

impl Seen {
    fn breath(&mut self, raw: u8) {
        self.breath_high = Some(self.breath_high.map_or(raw, |h| h.max(raw)));
    }

    fn bend(&mut self, raw: i32) {
        self.bend = Some(self.bend.map_or((raw, raw), |(l, h)| (l.min(raw), h.max(raw))));
    }
}

#[derive(Default)]
pub(super) struct Listening {
    monitor: Monitor,
    calibration: Option<Calibration>,
}

/// The settings this player's range asks for.
fn measured(idle: Seen, played: Seen, config: ControllerConfig) -> Result<ControllerConfig, String> {
    let floor = match idle.breath_high {
        Some(high) if high > 0 => high.saturating_add(IDLE_MARGIN).min(100),
        // Nothing at rest, or nothing sent at rest, is zero.
        _ => 0,
    };
    let max = played.breath_high.ok_or("no breath arrived: is the breath source right?")?;
    if max < floor + 2 * MIN_BREATH_SPAN {
        return Err(format!("breath only reached {max} (at rest {floor}): blow harder, then finish again"));
    }
    let percent = |raw: i32| raw.unsigned_abs() as f32 / BEND_SCALE * 100.0;
    let drift = idle.bend.map_or(0.0, |(low, high)| percent(low).max(percent(high)));
    let deadzone = if drift > 0.0 { (drift.ceil() + 1.0).min(30.0) as u8 } else { config.bend_deadzone.min(2) };
    // Both directions must reach the full bend, so the weaker one counts, if it was used.
    let full = played
        .bend
        .into_iter()
        .flat_map(|(low, high)| [percent(low.min(0)), percent(high.max(0))])
        .filter(|p| *p >= MEANT_BEND.max(f32::from(deadzone)))
        .reduce(f32::min);
    Ok(ControllerConfig {
        breath_floor: floor,
        breath_max: max,
        breath_gain: 100,
        bend_deadzone: deadzone,
        bend_full: full.map_or(config.bend_full, |p| p as u8),
        ..config
    }
    .clamped())
}

impl Session {
    pub(super) fn hear(&mut self, heard: Heard) {
        let config = self.setup.controller;
        let listening = &mut self.listening;
        let Some(step) = &mut listening.calibration else {
            listening.monitor.hear(heard, &config);
            let bound = self.presets().lock().unwrap_or_else(PoisonError::into_inner).bound(heard.msg);
            bound.into_iter().for_each(|what| self.listening.monitor.explain(heard.msg, what));
            return self.press_button(heard.msg);
        };
        let seen = match step {
            Calibration::Rest(seen) | Calibration::Play { played: seen, .. } => seen,
        };
        let [status, d1, d2] = [heard.msg as u8, (heard.msg >> 8) as u8 & 0x7f, (heard.msg >> 16) as u8 & 0x7f];
        let breath = match (config.breath_source, status & 0xf0, d1) {
            (BreathSource::Cc2, 0xb0, 2) | (BreathSource::Cc11, 0xb0, 11) | (BreathSource::Cc7, 0xb0, 7) => Some(d2),
            (BreathSource::Aftertouch, 0xd0, _) => Some(d1),
            _ => None,
        };
        if let Some(raw) = breath {
            seen.breath(raw);
        }
        if status & 0xf0 == 0xe0 {
            seen.bend((i32::from(d2) << 7 | i32::from(d1)) - 8192);
        }
        listening.monitor.hear(heard, &config);
    }

    /// One row per kind of message the controller has sent.
    pub fn monitor(&self) -> &[Row] {
        self.listening.monitor.rows()
    }

    /// Breath as the controller last sent it, from the source chosen for it.
    pub fn breath(&self) -> u8 {
        let live = || self.listening.monitor.breath(&self.setup.controller).unwrap_or(0);
        self.link.shown.hand().map_or_else(live, |(_, breath)| breath)
    }

    /// The last key pressed, while it is held.
    pub fn held(&self) -> Option<u8> {
        self.link.shown.hand().map(|(note, _)| note).or(self.listening.monitor.held())
    }

    pub fn clear_monitor(&mut self) {
        self.listening.monitor.clear();
    }

    /// What the player should do now, `rest` or `play`, while a calibration runs.
    pub fn calibration(&self) -> Option<&'static str> {
        self.listening.calibration.map(|step| match step {
            Calibration::Rest(_) => "rest",
            Calibration::Play { .. } => "play",
        })
    }

    /// Goes on with the calibration: rest, then play, then the settings that follow from both.
    pub fn calibrate(&mut self) -> Result<(), String> {
        let config = self.setup.controller;
        self.listening.calibration = match self.listening.calibration {
            None => {
                // A controller that sends only changes says nothing at rest: what it last sent holds.
                let monitor = &self.listening.monitor;
                let bend = monitor.bend().map(|b| (b, b));
                Some(Calibration::Rest(Seen { breath_high: monitor.breath(&config), bend }))
            }
            Some(Calibration::Rest(idle)) => Some(Calibration::Play { idle, played: Seen::default() }),
            Some(Calibration::Play { idle, played }) => {
                self.set_controller(measured(idle, played, config)?)?;
                None
            }
        };
        Ok(())
    }

    /// Leaves the settings as they were.
    pub fn cancel_calibration(&mut self) {
        self.listening.calibration = None;
    }

    /// Changes settings by name. Another `profile` brings its mapping and keeps the calibration.
    pub fn change_controller(&mut self, values: &Map<String, Value>) -> Result<(), String> {
        let mut config = self.setup.controller;
        if let Some(profile) = values.get("profile") {
            let mut asked = controller_to_value(&config);
            asked["profile"] = profile.clone();
            config = config.for_profile(controller_from_value(asked)?.profile);
        }
        let mut all = controller_to_value(&config);
        for (key, value) in values {
            *all.get_mut(key).ok_or_else(|| format!("no controller setting {key}"))? = value.clone();
        }
        self.set_controller(controller_from_value(all)?)
    }

    pub fn controller_view(&self) -> Value {
        let config = self.setup.controller;
        let curve = |points: i32, value: &dyn Fn(f32) -> f32| -> Vec<f32> {
            (0..=points).map(|i| (value(i as f32) * 1000.0).round() / 10.0).collect()
        };
        json!({
            "settings": controller_to_value(&config),
            "note": config.profile.note(),
            // Percent for every raw breath value, and for deflections in steps of 2 % from -100 %.
            "breathCurve": curve(127, &|raw| config.breath(raw as u8)),
            "bendCurve": curve(100, &|i| if config.bend_enabled { config.bend(i / 50.0 - 1.0) } else { 0.0 }),
            "calibration": self.calibration(),
        })
    }
}

/// What the settings can be set to, by id, with the names to show.
pub fn controller_choices() -> Value {
    let id = |config: ControllerConfig, key: &str| controller_to_value(&config)[key].clone();
    let base = ControllerConfig::default();
    let named = |id: Value, name: &str| json!({ "id": id, "name": name });
    let profile = ControllerProfile::ALL.map(|p| named(id(p.default_config(), "profile"), p.label()));
    let breath =
        BreathSource::ALL.map(|s| named(id(ControllerConfig { breath_source: s, ..base }, "breathSource"), s.label()));
    let glide = GlideMode::ALL.map(|m| named(id(ControllerConfig { glide_mode: m, ..base }, "glideMode"), m.label()));
    let bend = BendSource::ALL.map(|s| named(id(ControllerConfig { bend_source: s, ..base }, "bendSource"), s.label()));
    json!({ "profile": profile, "breathSource": breath, "glideMode": glide, "bendSource": bend })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(breath: Option<u8>, bend: Option<(i32, i32)>) -> Seen {
        Seen { breath_high: breath, bend }
    }

    #[test]
    fn a_calibration_follows_from_the_range_used() {
        let config = ControllerConfig::default();
        let c = measured(seen(Some(25), Some((-40, 90))), seen(Some(118), Some((-5000, 7000))), config).unwrap();
        assert_eq!((c.breath_floor, c.breath_max), (27, 118));
        assert_eq!((c.bend_deadzone, c.bend_full), (3, 61));
        assert_eq!((c.breath(25), c.breath(118), c.bend(-5000.0 / 8192.0)), (0.0, 1.0, -1.0));
        // Silent at rest and no bend played: only the breath maximum changes.
        let c = measured(seen(None, None), seen(Some(119), None), config).unwrap();
        assert_eq!((c.breath_floor, c.breath_max, c.bend_deadzone, c.bend_full), (0, 119, 0, 100));
        assert!(measured(seen(Some(25), None), seen(Some(30), None), config).is_err());
        assert!(measured(seen(Some(25), None), seen(None, None), config).is_err());
    }
}
