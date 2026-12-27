//! Wind controller settings, and the MIDI-fed part an engine plays when used on its own.

use crate::perform::{MidiAdapter, Part};

pub const CC_MOD: u8 = 1;
pub const CC_BREATH: u8 = 2;
pub const CC_PORTA_TIME: u8 = 5;
pub const CC_VOLUME: u8 = 7;
pub const CC_EXPRESSION: u8 = 11;
pub const CC_PORTA_ON: u8 = 65;
pub const CC_ALL_SOUND_OFF: u8 = 120;
pub const CC_ALL_NOTES_OFF: u8 = 123;

/// Hardware wind controller preset (sets sensible MIDI mapping defaults).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ControllerProfile {
    #[default]
    Ewi4000s,
    Ewi5000,
    EwiUsb,
    Aerophone,
    GenericWind,
}

impl ControllerProfile {
    pub const ALL: [ControllerProfile; 5] = [
        ControllerProfile::Ewi4000s,
        ControllerProfile::Ewi5000,
        ControllerProfile::EwiUsb,
        ControllerProfile::Aerophone,
        ControllerProfile::GenericWind,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ControllerProfile::Ewi4000s => "Akai EWI4000s",
            ControllerProfile::Ewi5000 => "Akai EWI5000 / Solo",
            ControllerProfile::EwiUsb => "Akai EWI USB",
            ControllerProfile::Aerophone => "Roland Aerophone",
            ControllerProfile::GenericWind => "Generic MIDI Wind",
        }
    }

    /// What to know about playing DigiWinds with this controller.
    pub fn note(self) -> &'static str {
        match self {
            ControllerProfile::Ewi4000s => {
                "Turn the PB W knob up and touch the earth and bend plates for pitch bend; set the glide threshold above the idle CC 5 for crisp trills."
            }
            ControllerProfile::Ewi5000 => "Sends CC 2 breath, CC 5 glide and pitch bend by default.",
            ControllerProfile::EwiUsb => "Uses CC 65 and CC 5 for glide.",
            ControllerProfile::Aerophone => {
                "Set MIDI CONTROL on, MIDI Speed 1 ms and MIDI Velocity Tongued on the instrument. Bite and thumb lever arrive as one pitch bend and cannot be told apart."
            }
            ControllerProfile::GenericWind => "Play each control and see in the monitor what it sends.",
        }
    }

    /// The mapping for this hardware model, with the calibration of a player not measured yet.
    pub fn default_config(self) -> ControllerConfig {
        let base = ControllerConfig {
            profile: self,
            breath_source: BreathSource::Cc2,
            breath_floor: 0,
            breath_max: 127,
            breath_curve: 0,
            breath_gain: 100,
            glide_mode: GlideMode::AutoCc5,
            glide_threshold: 4,
            glide_scale: 100,
            bend_enabled: true,
            bend_source: BendSource::PitchBend,
            bend_range_override: 0,
            bend_deadzone: 0,
            bend_full: 100,
            bend_curve: 0,
        };
        match self {
            ControllerProfile::Ewi4000s => ControllerConfig { glide_threshold: 12, ..base },
            ControllerProfile::Ewi5000 => ControllerConfig { glide_threshold: 8, ..base },
            ControllerProfile::EwiUsb => ControllerConfig { glide_mode: GlideMode::Cc65Gate, ..base },
            // It sends no glide: its CC 65, if any, is the thumb pad.
            ControllerProfile::Aerophone => ControllerConfig { glide_mode: GlideMode::Off, bend_deadzone: 2, ..base },
            ControllerProfile::GenericWind => base,
        }
    }
}

/// Which MIDI message drives breath pressure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BreathSource {
    #[default]
    Cc2,
    Cc11,
    Cc7,
    Aftertouch,
}

impl BreathSource {
    pub const ALL: [BreathSource; 4] =
        [BreathSource::Cc2, BreathSource::Cc11, BreathSource::Cc7, BreathSource::Aftertouch];

    pub fn label(self) -> &'static str {
        match self {
            BreathSource::Cc2 => "CC 2 (breath)",
            BreathSource::Cc11 => "CC 11 (expression)",
            BreathSource::Cc7 => "CC 7 (volume)",
            BreathSource::Aftertouch => "Aftertouch",
        }
    }
}

/// How portamento / glide plate MIDI messages are interpreted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GlideMode {
    /// Completely disable portamento/glide (instant trills).
    Off,
    /// Glide whenever CC 5 > `glide_threshold` (works with EWI4000s default where CC 65 is off,
    /// while ignoring resting/baseline CC 5 below threshold so trills stay crisp).
    #[default]
    AutoCc5,
    /// Require CC 65 >= 64 (Portamento On) AND CC 5 > `glide_threshold`.
    Cc65Gate,
    /// Always glide (uses CC 5 if above threshold, otherwise a gentle default scaled by `glide_scale`).
    Always,
}

impl GlideMode {
    pub const ALL: [GlideMode; 4] = [GlideMode::Off, GlideMode::AutoCc5, GlideMode::Cc65Gate, GlideMode::Always];

    pub fn label(self) -> &'static str {
        match self {
            GlideMode::Off => "Off",
            GlideMode::AutoCc5 => "From controller (CC 5)",
            GlideMode::Cc65Gate => "By glide switch (CC 65)",
            GlideMode::Always => "Always",
        }
    }
}

/// Which MIDI messages contribute to pitch bend / bite vibrato.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BendSource {
    /// Standard 14-bit Pitch Bend (`0xE0`).
    #[default]
    PitchBend,
    /// Pitch Bend (`0xE0`) plus CC 1 (Mod Wheel) mapped to upward bend.
    PitchBendAndCc1,
    /// Pitch Bend (`0xE0`) plus Channel Aftertouch (`0xD0`) mapped to upward bend.
    PitchBendAndAftertouch,
}

impl BendSource {
    pub const ALL: [BendSource; 3] =
        [BendSource::PitchBend, BendSource::PitchBendAndCc1, BendSource::PitchBendAndAftertouch];

    pub fn label(self) -> &'static str {
        match self {
            BendSource::PitchBend => "Pitch bend",
            BendSource::PitchBendAndCc1 => "Pitch bend and CC 1",
            BendSource::PitchBendAndAftertouch => "Pitch bend and aftertouch",
        }
    }
}

/// How a player's controller is read: what the device sends (sources, glide, bend range) and how
/// this player uses it (the calibration: floor, maximum, dead zone, curves). Plain data, safe to
/// send to the audio thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControllerConfig {
    pub profile: ControllerProfile,
    pub breath_source: BreathSource,
    /// Idle breath value mapped to 0 (`0..=100`).
    pub breath_floor: u8,
    /// Hardest breath the player uses, mapped to full scale (above the floor, up to 127).
    pub breath_max: u8,
    /// Response (`-100..=100`): 0 is linear, above it soft breath already counts for more.
    pub breath_curve: i8,
    /// Software breath sensitivity scaling (`50..=200` percent, 100 = 1×).
    pub breath_gain: u8,
    pub glide_mode: GlideMode,
    /// CC 5 values at or below this threshold are treated as 0 / off (`0..=127`).
    pub glide_threshold: u8,
    /// Glide time multiplier (`10..=200` percent, 100 = normal).
    pub glide_scale: u8,
    pub bend_enabled: bool,
    pub bend_source: BendSource,
    /// `0` = use patch/instrument default range; `1..=12` = override in semitones.
    pub bend_range_override: u8,
    /// Center deadzone (`0..=30` percent of half-scale) to ignore resting bend/bite drift.
    pub bend_deadzone: u8,
    /// Deflection that gives the full bend (`40..=100` percent).
    pub bend_full: u8,
    /// Response (`-100..=100`): 0 is linear, below it small bends are finer.
    pub bend_curve: i8,
}

/// Least distance between breath floor and maximum.
pub const MIN_BREATH_SPAN: u8 = 16;

/// Bends 0..1 onto itself.
fn curved(x: f32, curve: i8) -> f32 {
    if curve == 0 || x <= 0.0 || x >= 1.0 {
        return x;
    }
    x.powf((-f32::from(curve) / 50.0).exp2())
}

impl ControllerConfig {
    /// Every setting within its range.
    pub fn clamped(mut self) -> Self {
        self.breath_floor = self.breath_floor.min(100);
        self.breath_max = self.breath_max.clamp(self.breath_floor + MIN_BREATH_SPAN, 127);
        self.breath_curve = self.breath_curve.clamp(-100, 100);
        self.breath_gain = self.breath_gain.clamp(50, 200);
        self.glide_threshold = self.glide_threshold.min(127);
        self.glide_scale = self.glide_scale.clamp(10, 200);
        self.bend_range_override = self.bend_range_override.min(12);
        self.bend_deadzone = self.bend_deadzone.min(30);
        self.bend_full = self.bend_full.clamp(40, 100);
        self.bend_curve = self.bend_curve.clamp(-100, 100);
        self
    }

    /// The mapping of another controller with this player's calibration. The dead zone belongs to
    /// both: the larger one stays.
    pub fn for_profile(self, profile: ControllerProfile) -> Self {
        let mapping = profile.default_config();
        Self {
            breath_floor: self.breath_floor,
            breath_max: self.breath_max,
            breath_curve: self.breath_curve,
            breath_gain: self.breath_gain,
            bend_deadzone: self.bend_deadzone.max(mapping.bend_deadzone),
            bend_full: self.bend_full,
            bend_curve: self.bend_curve,
            ..mapping
        }
    }

    /// Calibrated pressure, 0..1, of a raw breath value.
    pub fn breath(&self, raw: u8) -> f32 {
        let (floor, max) = (f32::from(self.breath_floor), f32::from(self.breath_max));
        let base = ((f32::from(raw) - floor).max(0.0) * 127.0 / (max - floor).max(1.0)).min(127.0);
        // Untouched when linear, so rounding does not change what a take replays.
        let base = if self.breath_curve == 0 { base } else { curved(base / 127.0, self.breath_curve) * 127.0 };
        (base * (f32::from(self.breath_gain) / 100.0)).min(127.0) / 127.0
    }

    /// Calibrated bend, -1..1, of a deflection -1..1.
    pub fn bend(&self, deflection: f32) -> f32 {
        let dead = f32::from(self.bend_deadzone) / 100.0;
        let full = f32::from(self.bend_full) / 100.0;
        let share = ((deflection.abs() - dead).max(0.0) / (full - dead).max(0.1)).min(1.0);
        curved(share, self.bend_curve).copysign(deflection)
    }
}

impl Default for ControllerConfig {
    fn default() -> Self {
        ControllerProfile::Ewi4000s.default_config()
    }
}

/// What changed since the engine last looked.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Triggers {
    /// Gate went from off to on (new phrase).
    pub rising: bool,
    /// Sounding note changed while the gate stayed on (legato).
    pub legato: bool,
}

/// A MIDI adapter routed to one part: the edge through which callers that speak MIDI play an
/// engine. Allocates nothing.
#[derive(Debug, Clone, Default)]
pub struct Performance {
    pub adapter: MidiAdapter,
    pub part: Part,
}

impl Performance {
    /// Apply one channel-voice message.
    pub fn midi(&mut self, status: u8, d1: u8, d2: u8) {
        let part = &mut self.part;
        self.adapter.decode(status, d1, d2, |v| part.apply(v));
    }

    pub fn set_breath_floor(&mut self, floor: u8) {
        self.adapter.set_breath_floor(floor);
    }

    pub fn set_controller(&mut self, config: ControllerConfig) {
        let part = &mut self.part;
        self.adapter.set_config(config, |v| part.apply(v));
    }

    pub fn controller(&self) -> ControllerConfig {
        self.adapter.config()
    }

    /// Forget notes and controllers; keep instrument calibration.
    pub fn reset(&mut self) {
        self.part.reset();
        let part = &mut self.part;
        self.adapter.reset(|v| part.apply(v));
    }
}
