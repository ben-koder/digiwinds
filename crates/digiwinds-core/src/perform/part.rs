//! The state of one part: held keys, the sounding key and the latest continuous values.
//! Runs on the audio thread, so it never allocates.

use super::control::Control;
use super::tuning::Tuning;
use super::value::{Axis, KeyToken, Value};
use crate::instrument::{Articulation, Articulator};
use crate::synth::Triggers;

const MAX_HELD: usize = 16;
const IDLE_PITCH: f32 = 60.0;

#[derive(Debug, Clone)]
pub struct Part {
    held: [(KeyToken, f32); MAX_HELD],
    held_len: usize,
    /// Pitch of the sounding (or last sounded) key.
    pub pitch: f32,
    pub gate: bool,
    /// Calibrated pressure, 0..1.
    pub breath: f32,
    /// Normalized bend, -1..1.
    pub bend: f32,
    /// Glide time constant, s.
    pub glide_s: f32,
    /// The player's bend range, overriding the sound's.
    pub bend_range_override: Option<f32>,
    /// Semitones added by other controls than the player's bend.
    pub bend_add: f32,
    /// Modulation wheel or thumb pad, and aftertouch, 0..1.
    pub modulation: f32,
    pub pressure: f32,
    tuning: Tuning,
    /// Semitones the tuning adds to each pitch class.
    tuned: [f32; 12],
    /// Velocity of the last key press; kept because some controllers carry tonguing in it.
    pub velocity: Option<f32>,
    /// Releases that matched no held key.
    pub unmatched_releases: u32,
    triggers: Triggers,
    /// Breath history and attack analysis; independent of the sound.
    artic: Articulator,
}

impl Default for Part {
    fn default() -> Self {
        Self {
            held: [(0, IDLE_PITCH); MAX_HELD],
            held_len: 0,
            pitch: IDLE_PITCH,
            gate: false,
            breath: 0.0,
            bend: 0.0,
            glide_s: 0.0,
            bend_range_override: None,
            bend_add: 0.0,
            modulation: 0.0,
            pressure: 0.0,
            tuning: Tuning::default(),
            tuned: [0.0; 12],
            velocity: None,
            unmatched_releases: 0,
            triggers: Triggers::default(),
            artic: Articulator::new(0),
        }
    }
}

impl Part {
    pub fn apply(&mut self, value: Value) {
        match value {
            Value::KeyDown { key, pitch, velocity } => {
                self.velocity = velocity;
                self.press(key, pitch);
            }
            Value::KeyUp { key } => self.release(key),
            Value::Breath(b) => self.breath = finite(b).clamp(0.0, 1.0),
            Value::Bend(b) => self.bend = finite(b).clamp(-1.0, 1.0),
            Value::Glide(s) => self.glide_s = finite(s).max(0.0),
            Value::BendRange(r) => self.bend_range_override = r,
            Value::BendAdd(s) => self.bend_add = finite(s).clamp(-24.0, 24.0),
            Value::Expression { axis, value } => {
                let value = finite(value).clamp(0.0, 1.0);
                match axis {
                    Axis::Modulation => self.modulation = value,
                    Axis::Pressure => self.pressure = value,
                }
            }
            Value::AllKeysUp => self.all_keys_up(),
        }
    }

    /// Advances the interpretation by one control tick of `block_s` seconds and returns what
    /// engines see. Call exactly once per tick, however many engines play the part.
    pub fn tick(&mut self, block_s: f32) -> Control {
        let triggers = self.take_triggers();
        let (gate, note, breath) = (self.gate, self.note(), self.breath_units());
        let art = self.artic.update(triggers, gate, note, breath, block_s);
        Control {
            triggers,
            gate,
            pitch: self.pitch + self.tuned[usize::from(note % 12)],
            note,
            breath,
            bend: self.bend,
            bend_range_override: self.bend_range_override,
            bend_add: self.bend_add,
            glide_s: self.glide_s,
            modulation: self.modulation,
            pressure: self.pressure,
            art,
        }
    }

    pub fn tuning(&self) -> Tuning {
        self.tuning
    }

    pub fn set_tuning(&mut self, tuning: Tuning) {
        self.tuning = tuning.clamped();
        self.tuned = self.tuning.offsets();
    }

    pub fn articulation(&self) -> Articulation {
        self.artic.state()
    }

    /// Breath on the engines' 0..=127 scale.
    pub fn breath_units(&self) -> f32 {
        self.breath * 127.0
    }

    /// Sounding key as a note number.
    pub fn note(&self) -> u8 {
        self.pitch.round().clamp(0.0, 127.0) as u8
    }

    /// Bend in semitones; the player's range if set, else the sound's `default_range`.
    pub fn bend_semitones(&self, default_range: f32) -> f32 {
        self.bend * self.bend_range_override.unwrap_or(default_range)
    }

    pub fn held_len(&self) -> usize {
        self.held_len
    }

    /// Returns and clears the pending triggers.
    pub fn take_triggers(&mut self) -> Triggers {
        std::mem::take(&mut self.triggers)
    }

    /// Releases every key.
    pub fn all_keys_up(&mut self) {
        self.held_len = 0;
        self.gate = false;
    }

    /// For a change of sound: held keys need a fresh press, breath history carries on.
    pub fn drop_keys(&mut self) {
        self.all_keys_up();
        self.triggers = Triggers::default();
    }

    /// Forgets keys and continuous values; keeps the player's settings.
    pub fn reset(&mut self) {
        *self = Self {
            bend_range_override: self.bend_range_override,
            tuning: self.tuning,
            tuned: self.tuned,
            ..Self::default()
        };
    }

    fn press(&mut self, key: KeyToken, pitch: f32) {
        self.remove(key);
        if self.held_len == MAX_HELD {
            self.held.copy_within(1..MAX_HELD, 0);
            self.held_len -= 1;
        }
        self.held[self.held_len] = (key, pitch);
        self.held_len += 1;
        self.sound(pitch);
    }

    fn release(&mut self, key: KeyToken) {
        if !self.remove(key) {
            self.unmatched_releases = self.unmatched_releases.saturating_add(1);
            return;
        }
        match self.held_len {
            0 => self.gate = false,
            n => self.sound(self.held[n - 1].1),
        }
    }

    fn sound(&mut self, pitch: f32) {
        if !self.gate {
            self.triggers.rising = true;
        } else if pitch != self.pitch {
            self.triggers.legato = true;
        }
        self.pitch = pitch;
        self.gate = true;
    }

    fn remove(&mut self, key: KeyToken) -> bool {
        let Some(i) = self.held[..self.held_len].iter().position(|&(k, _)| k == key) else { return false };
        self.held.copy_within(i + 1..self.held_len, i);
        self.held_len -= 1;
        true
    }
}

fn finite(x: f32) -> f32 {
    if x.is_finite() {
        x
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn down(p: &mut Part, key: u16) {
        p.apply(Value::KeyDown { key, pitch: key as f32, velocity: None });
    }

    #[test]
    fn legato_keeps_gate_and_release_falls_back() {
        let mut p = Part::default();
        down(&mut p, 60);
        assert_eq!(p.take_triggers(), Triggers { rising: true, legato: false });
        down(&mut p, 62);
        assert_eq!(p.take_triggers(), Triggers { rising: false, legato: true });
        p.apply(Value::KeyUp { key: 62 });
        assert!(p.gate);
        assert_eq!(p.note(), 60);
        p.apply(Value::KeyUp { key: 60 });
        assert!(!p.gate);
    }

    #[test]
    fn unmatched_releases_are_counted_and_change_nothing() {
        let mut p = Part::default();
        down(&mut p, 60);
        p.apply(Value::KeyUp { key: 70 });
        assert!(p.gate);
        assert_eq!(p.unmatched_releases, 1);
    }

    #[test]
    fn overflowing_held_keys_drop_the_oldest() {
        let mut p = Part::default();
        for n in 40..60 {
            down(&mut p, n);
        }
        assert_eq!(p.held_len(), MAX_HELD);
        assert_eq!(p.note(), 59);
    }

    #[test]
    fn the_player_bend_range_wins_over_the_sound() {
        let mut p = Part::default();
        p.apply(Value::Bend(1.0));
        assert_eq!(p.bend_semitones(2.0), 2.0);
        p.apply(Value::BendRange(Some(5.0)));
        assert_eq!(p.bend_semitones(2.0), 5.0);
        p.reset();
        assert_eq!(p.bend_range_override, Some(5.0));
    }

    #[test]
    fn non_finite_values_are_neutralised() {
        let mut p = Part::default();
        p.apply(Value::Breath(f32::NAN));
        p.apply(Value::Bend(f32::INFINITY));
        assert_eq!((p.breath, p.bend), (0.0, 0.0));
    }
}
