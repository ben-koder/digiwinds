use std::fmt;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    EmptyInput,
    Truncated { expected: usize, actual: usize },
    InvalidSysexHeader,
    InvalidSysexTrailer,
    InvalidManufacturer { found: u8 },
    InvalidModel { found: u8 },
    InvalidProgramNumber { value: u8 },
    BankBodyNotFound,
    NoPatchesFound,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyInput => write!(f, "empty input"),
            Self::Truncated { expected, actual } => {
                write!(f, "truncated data: expected {expected} bytes, got {actual}")
            }
            Self::InvalidSysexHeader => write!(f, "message does not start with F0 47 64"),
            Self::InvalidSysexTrailer => write!(f, "message does not end with F7"),
            Self::InvalidManufacturer { found } => {
                write!(f, "unexpected SysEx manufacturer 0x{found:02X}")
            }
            Self::InvalidModel { found } => write!(f, "unexpected SysEx model 0x{found:02X}"),
            Self::InvalidProgramNumber { value } => {
                write!(f, "program number {value} is outside 0..=99")
            }
            Self::BankBodyNotFound => write!(f, "legacy .bnk file has no BODY marker"),
            Self::NoPatchesFound => write!(f, "no EWI4000s patches found"),
        }
    }
}

impl std::error::Error for Error {}
