//! Protocol decoder and calibration for one MIDI connection: channel messages in, values out.
//! Holds the paired-control state (glide switch and time, bend and its extra source).

use super::value::{Axis, KeyToken, Value};
use crate::synth::{
    BendSource, BreathSource, ControllerConfig, GlideMode, CC_ALL_NOTES_OFF, CC_ALL_SOUND_OFF, CC_BREATH,
    CC_EXPRESSION, CC_MOD, CC_PORTA_ON, CC_PORTA_TIME, CC_VOLUME,
};

#[derive(Debug, Clone, Default)]
pub struct MidiAdapter {
    config: ControllerConfig,
    /// Last pitch bend, -8192..=8191.
    bend: i16,
    mod_wheel: u8,
    aftertouch: u8,
    glide_on: bool,
    glide_time: u8,
    /// Semitones from [`bend_add_message`].
    bend_add: f32,
}

/// Status bytes MIDI leaves undefined. Hosts drop system messages from devices, so only the
/// router can produce these; they travel with a part's messages and into its takes.
const BEND_ADD: u8 = 0xf4;
const GAIN: u8 = 0xf5;
const BEND_ADD_STEPS: f32 = 256.0;

/// A packed message that sets what pedals add to the pitch.
pub fn bend_add_message(semitones: f32) -> u32 {
    let steps = (semitones * BEND_ADD_STEPS).round().clamp(-8192.0, 8191.0) as i32 + 8192;
    u32::from(BEND_ADD) | ((steps & 0x7f) as u32) << 8 | ((steps >> 7) as u32) << 16
}

/// A packed message that sets a part's level, 127 being unity.
pub fn gain_message(value: u8) -> u32 {
    u32::from(GAIN) | u32::from(value & 0x7f) << 8
}

/// The level of a [`gain_message`], 0..1.
pub fn gain_of(msg: u32) -> Option<f32> {
    (msg as u8 == GAIN).then(|| f32::from((msg >> 8) as u8 & 0x7f) / 127.0)
}

/// The token of a MIDI key: channel and note number.
pub fn key_token(status: u8, note: u8) -> KeyToken {
    u16::from(status & 0x0f) << 8 | u16::from(note & 0x7f)
}

impl MidiAdapter {
    pub fn config(&self) -> ControllerConfig {
        self.config
    }

    /// Changes calibration and bindings, and re-emits the values that depend on them.
    pub fn set_config(&mut self, config: ControllerConfig, mut emit: impl FnMut(Value)) {
        self.config = config.clamped();
        self.emit_settings(&mut emit);
        emit(Value::Bend(self.bend_value()));
    }

    /// The idle breath value mapped to zero; affects breath messages from now on.
    pub fn set_breath_floor(&mut self, floor: u8) {
        self.config = ControllerConfig { breath_floor: floor, ..self.config }.clamped();
    }

    /// Forgets the controllers' positions; keeps the calibration.
    pub fn reset(&mut self, mut emit: impl FnMut(Value)) {
        if self.bend_add != 0.0 {
            emit(Value::BendAdd(0.0));
        }
        *self = Self { config: self.config, ..Self::default() };
        self.emit_settings(&mut emit);
    }

    /// Emits the values a fresh part needs to agree with the controllers' positions.
    pub fn emit_state(&self, mut emit: impl FnMut(Value)) {
        self.emit_settings(&mut emit);
        emit(Value::Bend(self.bend_value()));
        if self.bend_add != 0.0 {
            emit(Value::BendAdd(self.bend_add));
        }
    }

    fn emit_settings(&self, emit: &mut impl FnMut(Value)) {
        let over = self.config.bend_range_override;
        emit(Value::BendRange((over > 0).then_some(f32::from(over))));
        emit(Value::Glide(self.glide_tau_s()));
    }

    /// Decodes one channel-voice message. All channels are accepted.
    pub fn decode(&mut self, status: u8, d1: u8, d2: u8, mut emit: impl FnMut(Value)) {
        let d1 = d1 & 0x7f;
        let d2 = d2 & 0x7f;
        if status == BEND_ADD {
            let steps = i32::from(d2) << 7 | i32::from(d1);
            self.bend_add = (steps - 8192) as f32 / BEND_ADD_STEPS;
            emit(Value::BendAdd(self.bend_add));
            return;
        }
        match status & 0xf0 {
            0x90 if d2 > 0 => emit(Value::KeyDown {
                key: key_token(status, d1),
                pitch: f32::from(d1),
                velocity: Some(f32::from(d2) / 127.0),
            }),
            0x90 | 0x80 => emit(Value::KeyUp { key: key_token(status, d1) }),
            0xb0 => self.control(d1, d2, &mut emit),
            0xd0 => {
                self.aftertouch = d1;
                emit(Value::Expression { axis: Axis::Pressure, value: f32::from(d1) / 127.0 });
                if self.config.breath_source == BreathSource::Aftertouch {
                    emit(Value::Breath(self.config.breath(d1)));
                }
                if self.config.bend_source == BendSource::PitchBendAndAftertouch {
                    emit(Value::Bend(self.bend_value()));
                }
            }
            0xe0 => {
                self.bend = ((i16::from(d2)) << 7 | i16::from(d1)) - 8192;
                emit(Value::Bend(self.bend_value()));
            }
            _ => {}
        }
    }

    fn control(&mut self, cc: u8, value: u8, emit: &mut impl FnMut(Value)) {
        let source = self.config.breath_source;
        let breath = match cc {
            CC_BREATH => source == BreathSource::Cc2,
            CC_EXPRESSION => source == BreathSource::Cc11,
            CC_VOLUME => source == BreathSource::Cc7,
            _ => false,
        };
        if breath {
            emit(Value::Breath(self.config.breath(value)));
            return;
        }
        match cc {
            CC_MOD => {
                self.mod_wheel = value;
                emit(Value::Expression { axis: Axis::Modulation, value: f32::from(value) / 127.0 });
                if self.config.bend_source == BendSource::PitchBendAndCc1 {
                    emit(Value::Bend(self.bend_value()));
                }
            }
            CC_PORTA_TIME => {
                self.glide_time = value;
                emit(Value::Glide(self.glide_tau_s()));
            }
            CC_PORTA_ON => {
                self.glide_on = value >= 64;
                emit(Value::Glide(self.glide_tau_s()));
            }
            CC_ALL_SOUND_OFF | CC_ALL_NOTES_OFF => emit(Value::AllKeysUp),
            _ => {}
        }
    }

    /// Effective portamento time constant in seconds, or `0.0` when glide is inactive.
    pub fn glide_tau_s(&self) -> f32 {
        let c = self.config;
        let scale = f32::from(c.glide_scale) / 100.0;
        let thresh = c.glide_threshold;
        let span = || (f32::from(self.glide_time - thresh) / f32::from((127 - thresh).max(1))).clamp(0.0, 1.0);
        let over = self.glide_time > thresh;
        let effective = match c.glide_mode {
            GlideMode::AutoCc5 if over => span(),
            GlideMode::Cc65Gate if self.glide_on && over => span(),
            GlideMode::Always => {
                if over {
                    span()
                } else {
                    0.35
                }
            }
            _ => return 0.0,
        };
        (0.002 + effective * effective * 0.6) * scale
    }

    /// Bend after enable, dead zone and the bound extra source.
    fn bend_value(&self) -> f32 {
        let c = self.config;
        if !c.bend_enabled {
            return 0.0;
        }
        let norm = c.bend(f32::from(self.bend) / 8192.0);
        let extra = match c.bend_source {
            BendSource::PitchBend => 0.0,
            BendSource::PitchBendAndCc1 => f32::from(self.mod_wheel) / 127.0,
            BendSource::PitchBendAndAftertouch => f32::from(self.aftertouch) / 127.0,
        };
        (norm + extra).clamp(-1.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::perform::Part;
    use crate::synth::ControllerProfile;

    struct Rig {
        adapter: MidiAdapter,
        part: Part,
    }

    impl Rig {
        fn new() -> Self {
            Self { adapter: MidiAdapter::default(), part: Part::default() }
        }

        fn midi(&mut self, status: u8, d1: u8, d2: u8) {
            let part = &mut self.part;
            self.adapter.decode(status, d1, d2, |v| part.apply(v));
        }

        fn configure(&mut self, change: impl FnOnce(&mut ControllerConfig)) {
            let mut c = self.adapter.config();
            change(&mut c);
            let part = &mut self.part;
            self.adapter.set_config(c, |v| part.apply(v));
        }
    }

    #[test]
    fn velocity_zero_releases_and_falls_back() {
        let mut r = Rig::new();
        r.midi(0x90, 60, 100);
        r.midi(0x90, 62, 100);
        r.midi(0x90, 62, 0);
        assert!(r.part.gate);
        assert_eq!(r.part.note(), 60);
        r.midi(0x80, 60, 0);
        assert!(!r.part.gate);
    }

    #[test]
    fn all_notes_off_releases_every_channel() {
        let mut r = Rig::new();
        r.midi(0x90, 60, 100);
        r.midi(0xb3, CC_ALL_NOTES_OFF, 0);
        assert!(!r.part.gate);
        assert_eq!(r.part.held_len(), 0);
    }

    #[test]
    fn pitch_bend_is_centred() {
        let mut r = Rig::new();
        r.midi(0xe0, 0x00, 0x40);
        assert_eq!(r.part.bend, 0.0);
        r.midi(0xe0, 0x7f, 0x7f);
        assert_eq!(r.part.bend, 8191.0 / 8192.0);
        r.midi(0xe0, 0, 0);
        assert_eq!(r.part.bend, -1.0);
    }

    #[test]
    fn breath_floor_maps_idle_to_zero_and_keeps_full_scale() {
        let mut r = Rig::new();
        r.adapter.set_breath_floor(26);
        for (raw, want) in [(25, 0.0), (26, 0.0), (127, 127.0), (76, 62.87)] {
            r.midi(0xb0, CC_BREATH, raw);
            assert!((r.part.breath_units() - want).abs() < 0.1, "{raw}");
        }
    }

    #[test]
    fn the_player_calibration_shapes_breath_and_bend() {
        let c = ControllerConfig { breath_floor: 20, breath_max: 110, ..Default::default() };
        assert_eq!((c.breath(20), c.breath(110), c.breath(127)), (0.0, 1.0, 1.0));
        assert!((c.breath(65) - 0.5).abs() < 1e-6);
        let soft = ControllerConfig { breath_curve: 50, ..c };
        assert!((soft.breath(65) - 0.5f32.sqrt()).abs() < 1e-6);
        assert_eq!((soft.breath(20), soft.breath(110)), (0.0, 1.0));
        for curve in [-100, -30, 0, 30, 100] {
            let c = ControllerConfig { breath_curve: curve, bend_curve: curve, bend_deadzone: 5, ..c };
            assert!((21..=110).all(|raw| c.breath(raw) > c.breath(raw - 1)), "{curve}");
            assert!((0..100).all(|i| c.bend(i as f32 / 100.0) == -c.bend(-i as f32 / 100.0)), "{curve}");
        }
        let c = ControllerConfig { bend_deadzone: 10, bend_full: 60, ..c };
        assert_eq!((c.bend(0.1), c.bend(-0.6), c.bend(1.0)), (0.0, -1.0, 1.0));
        assert!((c.bend(0.35) - 0.5).abs() < 1e-6);
        // Out-of-range settings cannot divide by zero or turn the scale round.
        let wild = ControllerConfig { breath_floor: 255, breath_max: 0, bend_full: 0, ..c }.clamped();
        assert_eq!((wild.breath_floor, wild.breath_max, wild.bend_full), (100, 116, 40));
    }

    #[test]
    fn another_controller_keeps_the_calibration() {
        let mine = ControllerConfig { breath_floor: 26, breath_max: 118, bend_curve: -20, ..Default::default() };
        let c = mine.for_profile(ControllerProfile::Aerophone);
        assert_eq!((c.breath_floor, c.breath_max, c.bend_curve), (26, 118, -20));
        assert_eq!((c.profile, c.glide_mode, c.bend_deadzone), (ControllerProfile::Aerophone, GlideMode::Off, 2));
    }

    /// Normalizing to 0..1 and scaling back must not move any uncalibrated CC value.
    #[test]
    fn normalized_breath_returns_to_the_same_units() {
        let mut r = Rig::new();
        for raw in 0..=127 {
            r.midi(0xb0, CC_BREATH, raw);
            assert_eq!(r.part.breath_units(), f32::from(raw));
        }
    }

    #[test]
    fn glide_threshold_and_modes() {
        let mut r = Rig::new();
        r.midi(0xb0, CC_PORTA_TIME, 10);
        assert_eq!(r.part.glide_s, 0.0);
        r.midi(0xb0, CC_PORTA_TIME, 40);
        assert!(r.part.glide_s > 0.0);
        r.configure(|c| c.glide_mode = GlideMode::Off);
        assert_eq!(r.part.glide_s, 0.0);
        r.configure(|c| c.glide_mode = GlideMode::Cc65Gate);
        assert_eq!(r.part.glide_s, 0.0);
        r.midi(0xb0, CC_PORTA_ON, 127);
        assert!(r.part.glide_s > 0.0);
    }

    #[test]
    fn bend_enable_override_and_dead_zone() {
        let mut r = Rig::new();
        r.midi(0xe0, 0x7f, 0x7f);
        assert!((r.part.bend_semitones(2.0) - 2.0).abs() < 0.01);
        r.configure(|c| c.bend_range_override = 5);
        assert!((r.part.bend_semitones(2.0) - 5.0).abs() < 0.01);
        r.configure(|c| c.bend_enabled = false);
        assert_eq!(r.part.bend_semitones(2.0), 0.0);
        r.configure(|c| (c.bend_enabled, c.bend_deadzone) = (true, 15));
        r.midi(0xe0, 0x20, 0x46); // 800 above centre, about 10 %
        assert_eq!(r.part.bend_semitones(2.0), 0.0);
    }
}
