//! The minimum performance vocabulary (architecture, section 3).

/// Identifies one held key, so that a release matches the press that made it.
pub type KeyToken = u16;

/// Named expression axes. Unused ones are reported, not invented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    /// Modulation wheel or thumb pad (CC 1), 0..1.
    Modulation,
    /// Channel pressure, 0..1.
    Pressure,
}

/// What a performance event does. Values are finite and already calibrated.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    /// `pitch` in fractional semitones (69 = A4). Velocity is not breath.
    KeyDown {
        key: KeyToken,
        pitch: f32,
        velocity: Option<f32>,
    },
    KeyUp {
        key: KeyToken,
    },
    /// Absolute calibrated pressure proxy, 0..1, valid with no key held.
    Breath(f32),
    /// Signed normalized deflection after calibration, -1..1; the part converts it to semitones.
    Bend(f32),
    /// Effective glide time constant in seconds; zero disables glide.
    Glide(f32),
    Expression {
        axis: Axis,
        value: f32,
    },
    /// The player's explicit bend range in semitones; `None` uses the sound's own.
    BendRange(Option<f32>),
    /// Semitones added to the pitch beside the player's own bend (a pedal).
    BendAdd(f32),
    /// Release every key normally, letting notes ring out.
    AllKeysUp,
}
