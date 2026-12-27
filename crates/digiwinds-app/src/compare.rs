//! The comparison tool: where do two renders of a performance first differ?
//!
//! A render is written as a float WAV file plus a trace, a text file of the values applied to the
//! part (`E` lines) and what the voice was given at each control tick (`T` lines). A comparison of
//! silence always passes, so silent and empty renders are refused.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::offline::Rendering;

/// Below this peak a render counts as silent.
const SILENCE: f32 = 1e-4;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Recorded {
    pub sample_rate: u32,
    pub left: Vec<f32>,
    pub right: Vec<f32>,
    /// Trace lines; empty when there is no trace.
    pub events: Vec<String>,
    pub ticks: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Divergence {
    /// Index in the list of events or ticks, or the audio frame.
    pub index: usize,
    pub a: String,
    pub b: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Report {
    pub event: Option<Divergence>,
    pub tick: Option<Divergence>,
    pub frame: Option<Divergence>,
    /// Both renders had traces to compare.
    pub traced: bool,
}

impl Report {
    pub fn identical(&self) -> bool {
        self.event.is_none() && self.tick.is_none() && self.frame.is_none()
    }
}

impl From<&Rendering> for Recorded {
    fn from(r: &Rendering) -> Self {
        Self {
            sample_rate: r.sample_rate,
            left: r.left.clone(),
            right: r.right.clone(),
            events: r.events.iter().map(|(frame, v)| format!("{frame} {v:?}")).collect(),
            ticks: r.ticks.iter().map(|(frame, c)| format!("{frame} {c:?}")).collect(),
        }
    }
}

fn first_difference<T: PartialEq>(a: &[T], b: &[T], show: impl Fn(&T) -> String) -> Option<Divergence> {
    let index = a.iter().zip(b).position(|(x, y)| x != y).or((a.len() != b.len()).then(|| a.len().min(b.len())))?;
    let at = |list: &[T]| list.get(index).map_or_else(|| "(ends here)".into(), &show);
    Some(Divergence { index, a: at(a), b: at(b) })
}

/// Compares bit for bit.
pub fn compare(a: &Recorded, b: &Recorded) -> Result<Report, String> {
    for (name, r) in [("first", a), ("second", b)] {
        if r.left.is_empty() {
            return Err(format!("the {name} render is empty"));
        }
        if r.left.iter().chain(&r.right).all(|s| s.abs() < SILENCE) {
            return Err(format!("the {name} render is silent"));
        }
    }
    if a.sample_rate != b.sample_rate {
        return Err(format!("sample rates differ: {} and {}", a.sample_rate, b.sample_rate));
    }
    let traced = !a.ticks.is_empty() && !b.ticks.is_empty();
    let bits = |r: &Recorded| r.left.iter().zip(&r.right).map(|(l, r)| [l.to_bits(), r.to_bits()]).collect::<Vec<_>>();
    Ok(Report {
        event: traced.then(|| first_difference(&a.events, &b.events, String::clone)).flatten(),
        tick: traced.then(|| first_difference(&a.ticks, &b.ticks, String::clone)).flatten(),
        frame: first_difference(&bits(a), &bits(b), |f| {
            format!("[{}, {}]", f32::from_bits(f[0]), f32::from_bits(f[1]))
        }),
        traced,
    })
}

pub fn trace_path(wav: &Path) -> PathBuf {
    wav.with_extension("trace")
}

/// Stereo 32-bit float WAV.
pub fn wav_bytes(sample_rate: u32, left: &[f32], right: &[f32]) -> Vec<u8> {
    let data = left.len().min(right.len()) * 8;
    let mut out = Vec::with_capacity(44 + data);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&3u16.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 8).to_le_bytes());
    out.extend_from_slice(&8u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data as u32).to_le_bytes());
    for (l, r) in left.iter().zip(right) {
        out.extend_from_slice(&l.to_le_bytes());
        out.extend_from_slice(&r.to_le_bytes());
    }
    out
}

/// Writes the WAV file and its trace beside it.
pub fn write(wav: &Path, render: &Rendering) -> std::io::Result<()> {
    std::fs::write(wav, wav_bytes(render.sample_rate, &render.left, &render.right))?;
    let recorded = Recorded::from(render);
    let mut trace = String::new();
    for (tag, lines) in [("E", &recorded.events), ("T", &recorded.ticks)] {
        for line in lines {
            let _ = writeln!(trace, "{tag} {line}");
        }
    }
    std::fs::write(trace_path(wav), trace)
}

/// Reads a render written by [`write`]; the trace is optional.
pub fn read(wav: &Path) -> Result<Recorded, String> {
    let bytes = std::fs::read(wav).map_err(|e| format!("{}: {e}", wav.display()))?;
    let header = wav_bytes(0, &[], &[]);
    let same = |range: std::ops::Range<usize>| bytes.get(range.clone()) == header.get(range);
    if bytes.len() < 44 || !same(0..4) || !same(8..24) || !same(32..40) {
        return Err(format!("{}: not a stereo float WAV written by dw-lab", wav.display()));
    }
    let word = |i: usize| f32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
    let mut out = Recorded {
        sample_rate: u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]),
        ..Recorded::default()
    };
    for frame in 0..(bytes.len() - 44) / 8 {
        out.left.push(word(44 + frame * 8));
        out.right.push(word(48 + frame * 8));
    }
    if let Ok(trace) = std::fs::read_to_string(trace_path(wav)) {
        for line in trace.lines() {
            match line.split_once(' ') {
                Some(("E", rest)) => out.events.push(rest.into()),
                Some(("T", rest)) => out.ticks.push(rest.into()),
                _ => {}
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render() -> Recorded {
        Recorded {
            sample_rate: 48_000,
            left: vec![0.0, 0.5, 0.25],
            right: vec![0.0, 0.5, 0.25],
            events: vec!["0 a".into(), "16 b".into()],
            ticks: vec!["0 x".into(), "16 y".into()],
        }
    }

    #[test]
    fn reports_the_first_divergent_event_tick_and_frame() {
        assert!(compare(&render(), &render()).unwrap().identical());
        let mut other = render();
        other.events[1] = "32 b".into();
        other.ticks.pop();
        other.right[2] = 0.2;
        let report = compare(&render(), &other).unwrap();
        assert_eq!(report.event.unwrap().index, 1);
        assert_eq!(report.tick.unwrap(), Divergence { index: 1, a: "16 y".into(), b: "(ends here)".into() });
        assert_eq!(report.frame.unwrap().index, 2);
    }

    #[test]
    fn silent_and_empty_renders_are_refused() {
        let silent = Recorded { left: vec![0.0; 8], right: vec![0.0; 8], ..render() };
        assert!(compare(&silent, &silent).is_err());
        assert!(compare(&Recorded { left: vec![], right: vec![], ..render() }, &render()).is_err());
    }

    #[test]
    fn a_written_file_reads_back() {
        let dir = std::env::temp_dir().join(format!("dw-compare-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let r = render();
        let path = dir.join("a.wav");
        std::fs::write(&path, wav_bytes(48_000, &r.left, &r.right)).unwrap();
        let back = read(&path).unwrap();
        assert_eq!((back.left, back.sample_rate), (r.left, 48_000));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
