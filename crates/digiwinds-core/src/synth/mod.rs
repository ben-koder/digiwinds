//! Hardware-faithful EWI4000s preview engine.
//!
//! Oscillators, breath, filters, plus approximate formant / chorus / delay /
//! reverb. Those last blocks are documented guesses. The hardware anti-alias
//! stage is identical in every factory patch and is not modeled: our
//! oscillators are already band-limited.

mod breath;
mod engine;
pub mod extended;
mod filter;
mod fx;
mod limiter;
mod osc;
mod perf;
mod voice;

pub use breath::{map_breath, BreathSmoother};
pub use engine::{render_patch, Engine, PreviewParams};
pub use extended::{ewi_preset_by_id, EwiPreset, SynthExt, Vowel, DW_SYNTH_PRESETS};
pub use filter::{cutoff_hz, flush, FilterMode, Svf, SvfCoeffs};
pub use fx::{Fx, FxMode, FxParams, FxPreset, FxRack, FX_PRESETS};
pub use limiter::Limiter;
pub use osc::{midi_hz, mix_wave, poly_blep, Oscillator};
pub use perf::{
    BendSource, BreathSource, ControllerConfig, ControllerProfile, GlideMode, Performance, Triggers, MIN_BREATH_SPAN,
};
pub(crate) use perf::{
    CC_ALL_NOTES_OFF, CC_ALL_SOUND_OFF, CC_BREATH, CC_EXPRESSION, CC_MOD, CC_PORTA_ON, CC_PORTA_TIME, CC_VOLUME,
};
pub use voice::{Voice, VoiceInput, CONTROL_FRAMES};

pub const A4_HZ: f32 = 440.0;
pub const A4_MIDI: f32 = 69.0;
