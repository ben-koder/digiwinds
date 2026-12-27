//! Reads a set of reference recordings into measured notes, one thread per file.

use super::expression::{analyze_drift, Drift};
use super::fit::Target;
use super::load_file;
use super::note::{analyze_notes, Note};
use super::onset::{analyze_onset, Onset};
use super::par;

/// Listened to before a note, for its very beginning.
const LEAD_S: f32 = 0.15;
const DYNAMICS: [&str; 8] = ["ppp", "pp", "p", "mp", "mf", "f", "ff", "fff"];
/// Names written out, as in the Philharmonia samples.
const WRITTEN: [(&str, &str); 6] = [
    ("pianissimo", "pp"),
    ("piano", "p"),
    ("mezzo-piano", "mp"),
    ("mezzo-forte", "mf"),
    ("forte", "f"),
    ("fortissimo", "ff"),
];

/// One note of a recording.
#[derive(Debug, Clone)]
pub struct Recorded {
    pub file: String,
    pub dynamic: &'static str,
    /// The Philharmonia samples are normalized one by one: their levels say nothing.
    pub level_known: bool,
    pub note: Note,
    pub drift: Option<Drift>,
    pub onset: Option<Onset>,
}

impl Recorded {
    pub fn target(&self) -> Target {
        let mut spectrum = self.note.spectrum.clone();
        if !self.level_known {
            spectrum.level_db = f32::NAN;
        }
        Target { note: self.note.midi(), dynamic: self.dynamic, spectrum }
    }
}

/// The dynamic in a file name (`pp`, `mf`, `fortissimo`, …), and whether it is written out; "?" = none.
pub fn dynamic_of(path: &str) -> (&'static str, bool) {
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    let written = name.split(['.', '_', ' ']).find_map(|t| WRITTEN.iter().find(|(l, _)| *l == t).map(|(_, s)| *s));
    let short = || name.split(['.', '_', '-', ' ']).find_map(|t| DYNAMICS.iter().copied().find(|d| *d == t));
    (written.or_else(short).unwrap_or("?"), written.is_some())
}

/// How a note begins, from its own stretch of the recording.
fn onset(x: &[f32], sr: f32, note: &Note) -> Option<Onset> {
    let from = note.start.saturating_sub((LEAD_S * sr) as usize);
    let alone = Note { start: note.start - from, end: note.end - from, ..note.clone() };
    analyze_onset(&x[from..note.end], sr, &alone)
}

/// The notes of one recording. Its name tells the dynamic, if it is a good name.
pub fn measured(samples: &[f32], sample_rate: f32, name: &str, max_hz: f32) -> Vec<Recorded> {
    let (dynamic, written) = dynamic_of(name);
    let recorded = |note: Note| Recorded {
        file: name.into(),
        dynamic,
        level_known: !written,
        drift: analyze_drift(samples, sample_rate, &note),
        onset: onset(samples, sample_rate, &note),
        note,
    };
    analyze_notes(samples, sample_rate, max_hz).into_iter().map(recorded).collect()
}

/// The notes of all files, in order; `Err` for each file that could not be read.
pub fn read_recordings(files: &[String], max_hz: f32) -> Vec<Result<Vec<Recorded>, String>> {
    let read = |file: &String| -> Result<Vec<Recorded>, String> {
        let audio = load_file(file)?;
        Ok(measured(&audio.samples, audio.sample_rate, file, max_hz))
    };
    par::map(files, read)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamics_are_read_from_both_naming_styles() {
        assert_eq!(dynamic_of("a/Horn.pp.C4B4.aiff"), ("pp", false));
        assert_eq!(dynamic_of("french-horn_A2_1_mezzo-forte_normal.mp3"), ("mf", true));
        assert_eq!(dynamic_of("take.wav"), ("?", false));
    }
}
