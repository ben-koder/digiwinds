//! The musical boundary: typed values, the part that interprets them, and the MIDI adapter that
//! produces them. Nothing past the adapter sees channel messages or controller calibration.

mod control;
mod midi;
mod part;
mod tuning;
mod value;

pub use control::Control;
pub use midi::{bend_add_message, gain_message, gain_of, MidiAdapter};
pub use part::Part;
pub use tuning::{Temperament, Tuning, A4_RANGE};
pub use value::{Axis, KeyToken, Value};
