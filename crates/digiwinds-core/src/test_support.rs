//! Test data. The self-made patch is always there; Akai's factory bank is private and optional.

use crate::EwiPatch;

/// A self-made patch (`testdata/fixtures`), so the EWI engine is tested without private data.
pub(crate) fn test_patch() -> EwiPatch {
    EwiPatch::from_bytes(include_bytes!("../../../testdata/fixtures/dw_test_saw.syx")).expect("test patch")
}

/// A file from `testdata/factory`, or `None` (with a message) when the bank is not installed.
pub(crate) fn factory(file: &str) -> Option<Vec<u8>> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/factory").join(file);
    match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(_) => {
            eprintln!("SKIPPED: needs testdata/factory/{file} (Akai factory bank, not distributed)");
            None
        }
    }
}

/// Akai's "Singing Saw", for assertions tuned to that exact patch.
pub(crate) fn singing_saw() -> Option<EwiPatch> {
    factory("000_singing_saw.syx").map(|bytes| EwiPatch::from_bytes(&bytes).expect("factory patch"))
}
