//! Displayed program numbers vs the EWI4000s internal slot numbers.
//!
//! The player sees programs `0..=99`. Internally (and in SysEx) those map as:
//!
//! | Display | Internal |
//! |--------:|---------:|
//! |       0 |       99 |
//! |       1 |        0 |
//! |       2 |        1 |
//! |     ... |      ... |
//! |      99 |       98 |

use crate::{Error, Result};

/// Program number shown on the EWI and in the DigiWinds librarian.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DisplayProgram(u8);

/// Program number stored in the SysEx blob (`patch[5]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InternalProgram(u8);

impl DisplayProgram {
    pub const MIN: u8 = 0;
    pub const MAX: u8 = 99;

    pub const fn new(value: u8) -> Result<Self> {
        if value > Self::MAX {
            return Err(Error::InvalidProgramNumber { value });
        }
        Ok(Self(value))
    }

    pub const fn get(self) -> u8 {
        self.0
    }

    pub const fn to_internal(self) -> InternalProgram {
        InternalProgram(display_to_internal(self.0))
    }
}

impl InternalProgram {
    pub const MIN: u8 = 0;
    pub const MAX: u8 = 99;

    pub const fn new(value: u8) -> Result<Self> {
        if value > Self::MAX {
            return Err(Error::InvalidProgramNumber { value });
        }
        Ok(Self(value))
    }

    pub const fn get(self) -> u8 {
        self.0
    }

    pub const fn to_display(self) -> DisplayProgram {
        DisplayProgram(internal_to_display(self.0))
    }
}

/// Convert a displayed program `0..=99` to the instrument's internal number.
pub const fn display_to_internal(display: u8) -> u8 {
    if display == 0 {
        99
    } else {
        display - 1
    }
}

/// Convert an internal SysEx program number to the number shown to the player.
pub const fn internal_to_display(internal: u8) -> u8 {
    if internal == 99 {
        0
    } else {
        internal + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping_is_bijective_over_0_99() {
        for display in 0u8..=99 {
            let internal = display_to_internal(display);
            assert!(internal <= 99);
            assert_eq!(internal_to_display(internal), display);
        }
        for internal in 0u8..=99 {
            let display = internal_to_display(internal);
            assert_eq!(display_to_internal(display), internal);
        }
    }

    #[test]
    fn documented_edges() {
        assert_eq!(display_to_internal(0), 99);
        assert_eq!(display_to_internal(1), 0);
        assert_eq!(display_to_internal(99), 98);
        assert_eq!(internal_to_display(99), 0);
        assert_eq!(internal_to_display(0), 1);
        assert_eq!(internal_to_display(98), 99);
    }

    #[test]
    fn typed_wrappers_reject_out_of_range() {
        assert!(DisplayProgram::new(100).is_err());
        assert!(InternalProgram::new(100).is_err());
        assert_eq!(DisplayProgram::new(0).unwrap().to_internal(), InternalProgram::new(99).unwrap());
    }
}
