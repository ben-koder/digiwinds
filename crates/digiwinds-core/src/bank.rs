//! Bank file loaders for concatenated `.syx` dumps and Akai `.bnk` files.

use crate::ewi::patch::{EwiPatch, PATCH_LENGTH, STATUS_EOX, STATUS_SYSEX};
use crate::{Error, Result, PROGRAM_COUNT};

const BODY_MARKER: &[u8] = b"BODY";
const BODY_PREFIX_LEN: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BankFileKind {
    ConcatenatedSysex,
    AkaiBnk,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedBank {
    pub kind: BankFileKind,
    pub patches: Vec<EwiPatch>,
}

pub fn parse_bank(bytes: &[u8]) -> Result<ParsedBank> {
    if bytes.is_empty() {
        return Err(Error::EmptyInput);
    }
    if let Some(patches) = parse_concatenated_sysex(bytes)? {
        return Ok(ParsedBank { kind: BankFileKind::ConcatenatedSysex, patches });
    }
    if let Some(patches) = parse_akai_bnk(bytes)? {
        return Ok(ParsedBank { kind: BankFileKind::AkaiBnk, patches });
    }
    Err(Error::NoPatchesFound)
}

fn parse_concatenated_sysex(bytes: &[u8]) -> Result<Option<Vec<EwiPatch>>> {
    if bytes.first() != Some(&STATUS_SYSEX) {
        return Ok(None);
    }
    if bytes.len() % PATCH_LENGTH != 0 {
        return Err(Error::Truncated {
            expected: ((bytes.len() / PATCH_LENGTH) + 1) * PATCH_LENGTH,
            actual: bytes.len(),
        });
    }
    let mut patches = Vec::with_capacity(bytes.len() / PATCH_LENGTH);
    for chunk in bytes.chunks_exact(PATCH_LENGTH) {
        patches.push(EwiPatch::from_bytes(chunk)?);
    }
    if patches.is_empty() {
        return Ok(None);
    }
    Ok(Some(patches))
}

fn parse_akai_bnk(bytes: &[u8]) -> Result<Option<Vec<EwiPatch>>> {
    let Some(body_at) = find_subslice(bytes, BODY_MARKER) else {
        if bytes.starts_with(b"FORM") {
            return Err(Error::BankBodyNotFound);
        }
        return Ok(None);
    };
    let start = body_at + BODY_PREFIX_LEN;
    if start >= bytes.len() {
        return Err(Error::BankBodyNotFound);
    }
    let rest = &bytes[start..];
    let available = rest.len() / PATCH_LENGTH;
    if available == 0 {
        return Err(Error::NoPatchesFound);
    }
    let take = available.min(PROGRAM_COUNT);
    let mut patches = Vec::with_capacity(take);
    for i in 0..take {
        let offset = i * PATCH_LENGTH;
        let chunk = &rest[offset..offset + PATCH_LENGTH];
        if chunk[PATCH_LENGTH - 1] != STATUS_EOX {
            if i == 0 {
                return Err(Error::InvalidSysexTrailer);
            }
            break;
        }
        patches.push(EwiPatch::from_bytes(chunk)?);
    }
    if patches.is_empty() {
        return Err(Error::NoPatchesFound);
    }
    Ok(Some(patches))
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn factory_bnk() -> Option<Vec<u8>> {
        crate::test_support::factory("EWI4000_FactoryBank.bnk")
    }

    fn factory_syx() -> Option<Vec<u8>> {
        crate::test_support::factory("EWI4000_FactoryBank.syx")
    }

    #[test]
    fn factory_syx_has_100_named_patches() {
        let Some(bytes_syx) = factory_syx() else {
            return;
        };
        let bank = parse_bank(&bytes_syx).unwrap();
        assert_eq!(bank.kind, BankFileKind::ConcatenatedSysex);
        assert_eq!(bank.patches.len(), PROGRAM_COUNT);
        assert_eq!(bank.patches[0].name_string(), "Singing Saw");
        assert_eq!(bank.patches[99].name_string(), "ClareInNet");
        for (i, patch) in bank.patches.iter().enumerate() {
            assert_eq!(patch.internal_program.get() as usize, i);
            assert_eq!(patch.to_bytes().as_slice(), &bytes_syx[i * PATCH_LENGTH..(i + 1) * PATCH_LENGTH]);
        }
    }

    #[test]
    fn factory_bnk_matches_extracted_syx() {
        let Some(bytes_bnk) = factory_bnk() else {
            return;
        };
        let from_bnk = parse_bank(&bytes_bnk).unwrap();
        let Some(bytes_syx) = factory_syx() else {
            return;
        };
        let from_syx = parse_bank(&bytes_syx).unwrap();
        assert_eq!(from_bnk.kind, BankFileKind::AkaiBnk);
        assert_eq!(from_bnk.patches, from_syx.patches);
    }
}
