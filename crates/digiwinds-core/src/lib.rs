//! The DigiWinds sound engines, how they are played, and the tools that measure them.
//!
//! This crate knows no device, screen or file: hosts and tools build on it.

pub mod analysis;
pub mod bank;
pub mod ble_midi;
pub mod error;
pub mod ewi;
pub mod instrument;
pub mod perform;
pub mod render;
pub mod smf;
pub mod synth;
#[cfg(test)]
mod test_support;

pub use bank::parse_bank;
pub use error::{Error, Result};
pub use ewi::map::{display_to_internal, internal_to_display, DisplayProgram, InternalProgram};
pub use ewi::patch::{EwiPatch, PATCH_LENGTH};

pub use instrument::{EngineKind, Instrument, Rig};
pub use synth::{
    render_patch, BendSource, BreathSource, ControllerConfig, ControllerProfile, Engine, FxMode, FxParams, FxPreset,
    FxRack, GlideMode, PreviewParams, FX_PRESETS,
};

pub const PROGRAM_COUNT: usize = 100;
