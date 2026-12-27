//! Offline analysis of recordings and renders.
//!
//! Allocates freely; never used on the audio thread.

pub mod audio;
pub mod card;
pub mod compare;
pub mod expression;
pub mod fit;
pub mod foresight;
pub mod note;
pub mod onset;
pub mod par;
pub mod phrase;
pub mod recordings;
pub mod search;
pub mod stability;
pub mod transient;
pub mod vibrato;
pub mod wgfit;

pub use audio::{load_file, read_audio, Audio};
pub use compare::{anechoic, best_match, model_spectrum, shape_distance, BandResidual, Match};
pub use expression::{
    analyze_crescendo, analyze_drift, fit_crescendo, fit_drift, model_crescendo, model_drift, Crescendo, Drift,
};
pub use fit::{best_breath, cost, fit_harmonics, fit_noise, Cost, Fit, Target};
pub use note::{analyze_notes, measure, segment, yin, Note, Spectrum};
pub use phrase::{analyze_phrase, fit_slurs, instrument_slur, model_slur, SlurPair, Transition};
pub use recordings::{dynamic_of, measured, read_recordings, Recorded};
pub use stability::{scan_notes, scan_stability, trace_slur, Held, Stability, Tally};
pub use transient::{analyze_transient, fit_attack, median, model_transient, render_played, Pair, Transient};
pub use vibrato::{analyze_vibrato, fit_vibrato, model_vibrato, Vibrato, VibratoPair};
