//! What an engine sees at one control tick: the shared interpretation of the part.

use crate::instrument::Articulation;
use crate::synth::Triggers;

/// One snapshot per control tick. Sound-specific interpretation (the register break, the bend
/// range) is computed from it with the sound's own parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Control {
    pub triggers: Triggers,
    pub gate: bool,
    /// Sounding key in fractional semitones.
    pub pitch: f32,
    /// The same as a note number.
    pub note: u8,
    /// Calibrated pressure on the engines' 0..=127 scale.
    pub breath: f32,
    /// Normalized bend, -1..1.
    pub bend: f32,
    pub bend_range_override: Option<f32>,
    /// Semitones beside the player's own bend (a pedal, the simulated player's vibrato). Not part of
    /// `pitch`: an engine takes a change of that for a change of keys, and slurs.
    pub bend_add: f32,
    pub glide_s: f32,
    /// Modulation wheel or thumb pad, and aftertouch, 0..1.
    pub modulation: f32,
    pub pressure: f32,
    /// Attack, slur and release analysis, shared by every sound.
    pub art: Articulation,
}

impl Control {
    /// The whole bend in semitones; the player's range if set, else the sound's `default_range`.
    pub fn bend_semitones(&self, default_range: f32) -> f32 {
        self.bend * self.bend_range_override.unwrap_or(default_range) + self.bend_add
    }
}
