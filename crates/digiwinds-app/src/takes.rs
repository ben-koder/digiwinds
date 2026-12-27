//! The recorded takes at hand, for every client: listed, fetched, and prepared to be played by
//! the sound selected now.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use digiwinds_core::perform::{MidiAdapter, Value};
use digiwinds_core::synth::CONTROL_FRAMES;
use serde_json::json;

use crate::take::{Record, Take};

/// Takes listed, the newest first.
const LISTED: usize = 100;
/// Takes kept in memory where there is no place to save them.
const KEPT: usize = 20;
/// Longest text handed to a client.
const MAX_TEXT: usize = 64 << 20;
const MAX_SECONDS: f64 = 30.0 * 60.0;
const TAIL_S: f64 = 0.5;

enum Held {
    Here(Arc<Take>),
    File(PathBuf),
}

pub struct Entry {
    name: String,
    summary: serde_json::Value,
    held: Held,
}

impl Entry {
    fn new(name: String, take: &Take, held: Held) -> Self {
        let mut notes = 0;
        let mut sound = None;
        for record in &take.records {
            match record {
                Record::Event { value: Value::KeyDown { .. }, .. } => notes += 1,
                Record::Sound { id, .. } if sound.is_none() => sound = Some(id.clone()),
                _ => {}
            }
        }
        if notes == 0 {
            let on = |r: &&Record| matches!(r, Record::Raw { m, .. } if m[0] & 0xf0 == 0x90 && m[2] > 0);
            notes = take.records.iter().filter(on).count();
        }
        let summary = json!({
            "name": name,
            "seconds": (seconds(take) * 10.0).round() / 10.0,
            "notes": notes,
            "sound": sound,
            "complete": take.gaps() == 0,
        });
        Self { name, summary, held }
    }

    /// A take file, listed by its name without the ending.
    pub fn from_file(path: &Path) -> Result<Self, String> {
        let name = path.file_stem().and_then(|n| n.to_str()).ok_or("not a take file")?.to_string();
        let take = read(path)?;
        Ok(Self::new(name, &take, Held::File(path.into())))
    }
}

fn read(path: &Path) -> Result<Take, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Take::read(std::io::BufReader::new(file)).map_err(|e| format!("{}: {e}", path.display()))
}

fn seconds(take: &Take) -> f64 {
    let rate = f64::from(take.header.sample_rate.max(1));
    let of = |r: &Record| match r {
        Record::End { frame } => *frame as f64 / rate,
        Record::Raw { t, .. } => *t as f64 / 1e6,
        Record::Event { frame, .. } if take.header.sample_rate > 0 => *frame as f64 / rate,
        _ => 0.0,
    };
    take.records.iter().map(of).fold(0.0, f64::max)
}

/// The takes, the newest first.
#[derive(Default)]
pub struct Shelf {
    entries: Vec<Entry>,
    kept: usize,
}

/// The take files of a folder, the newest first by name. Slow: it reads them.
pub fn in_folder(dir: &Path) -> Vec<Entry> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .collect();
    paths.sort();
    paths.iter().rev().take(LISTED).filter_map(|p| Entry::from_file(p).ok()).collect()
}

impl Shelf {
    pub fn add(&mut self, entry: Entry) {
        self.entries.retain(|e| e.name != entry.name);
        self.entries.insert(0, entry);
        self.entries.truncate(LISTED);
    }

    /// Adds older ones after those already here.
    pub fn add_older(&mut self, entries: Vec<Entry>) {
        for entry in entries {
            if self.entries.len() < LISTED && self.entries.iter().all(|e| e.name != entry.name) {
                self.entries.push(entry);
            }
        }
    }

    /// Keeps a take in memory only, dropping the oldest when there are many.
    pub fn keep(&mut self, take: Take) {
        self.kept += 1;
        let name = format!("take-{}", self.kept);
        let take = Arc::new(take);
        self.add(Entry::new(name, &take, Held::Here(take.clone())));
        self.entries.truncate(KEPT);
    }

    pub fn list(&self) -> serde_json::Value {
        self.entries.iter().map(|e| e.summary.clone()).collect()
    }

    pub fn newest(&self) -> Option<&str> {
        self.entries.first().map(|e| e.name.as_str())
    }

    pub fn get(&self, name: &str) -> Result<Arc<Take>, String> {
        match self.entries.iter().find(|e| e.name == name).map(|e| &e.held) {
            Some(Held::Here(take)) => Ok(take.clone()),
            Some(Held::File(path)) => read(path).map(Arc::new),
            None => Err(format!("there is no take {name}")),
        }
    }

    /// The take as its file holds it.
    pub fn text(&self, name: &str) -> Result<String, String> {
        let mut bytes = Vec::new();
        self.get(name)?.write(&mut bytes).map_err(|e| e.to_string())?;
        if bytes.len() > MAX_TEXT {
            return Err(format!("{name} is too long to send"));
        }
        String::from_utf8(bytes).map_err(|e| e.to_string())
    }
}

/// What a take asks of a part, timed in frames from its start.
#[derive(Debug, Clone, PartialEq)]
pub struct Phrase {
    pub values: Vec<(u64, Value)>,
    pub end: u64,
}

/// The performance in `take` without its sounds and effects, at `rate`: the recorded events, or
/// the raw input read again if there are none.
pub fn phrase(take: &Take, rate: u32) -> Result<Phrase, String> {
    const TICK: u64 = CONTROL_FRAMES as u64;
    let length = seconds(take);
    if length > MAX_SECONDS {
        return Err("the take is longer than half an hour".into());
    }
    let from = u64::from(take.header.sample_rate);
    let events = take.records.iter().any(|r| matches!(r, Record::Event { .. }));
    let at_frame = |frame: u64| match from {
        0 => frame,
        from => (frame * u64::from(rate)).div_ceil(from).next_multiple_of(TICK),
    };
    let mut values: Vec<(u64, Value)> = Vec::new();
    let mut adapter = MidiAdapter::default();
    for record in &take.records {
        match record {
            Record::Event { frame, value, .. } => values.push((at_frame(*frame), *value)),
            Record::Panic { frame } => {
                values.extend([(at_frame(*frame), Value::AllKeysUp), (at_frame(*frame), Value::Breath(0.0))]);
            }
            Record::Controller { frame: 0, config } if !events => {
                adapter.set_config(*config, |v| values.push((0, v)));
            }
            Record::Raw { t, m, .. } if !events => {
                let frame = (u128::from(*t) * u128::from(rate)).div_ceil(1_000_000) as u64;
                adapter.decode(m[0], m[1], m[2], |v| values.push((frame.next_multiple_of(TICK), v)));
            }
            _ => {}
        }
    }
    if values.is_empty() {
        return Err("nothing was played in this take".into());
    }
    values.sort_by_key(|v| v.0);
    Ok(Phrase { values, end: ((length + TAIL_S) * f64::from(rate)) as u64 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Take {
        Take::read(include_bytes!("../../../testdata/fixtures/phrase.jsonl").as_slice()).unwrap()
    }

    #[test]
    fn a_shelf_lists_takes_from_memory_and_files() {
        let dir = std::env::temp_dir().join(format!("dw-takes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        fixture().write(std::fs::File::create(dir.join("take-old.jsonl")).unwrap()).unwrap();
        std::fs::write(dir.join("take-broken.jsonl"), "no").unwrap();
        let mut shelf = Shelf::default();
        shelf.keep(fixture());
        shelf.add_older(in_folder(&dir));
        let list = shelf.list();
        assert_eq!((list[0]["name"].as_str(), list[1]["name"].as_str()), (Some("take-1"), Some("take-old")));
        assert_eq!(list.as_array().unwrap().len(), 2);
        assert!(list[1]["notes"].as_u64().unwrap() > 0 && list[1]["seconds"].as_f64().unwrap() > 0.5, "{list}");
        for name in ["take-1", "take-old"] {
            assert_eq!(Take::read(shelf.text(name).unwrap().as_bytes()).unwrap(), fixture());
        }
        assert!(shelf.get("../take-old").is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_phrase_keeps_its_time_at_another_rate() {
        let [a, b] = [48_000, 96_000].map(|rate| phrase(&fixture(), rate).unwrap());
        assert_eq!(a.values.len(), b.values.len());
        for ((fa, va), (fb, vb)) in a.values.iter().zip(&b.values) {
            assert_eq!(va, vb);
            assert!((*fa as f64 / 48_000.0 - *fb as f64 / 96_000.0).abs() < 0.001);
        }
        assert!(phrase(&Take::new(fixture().header), 48_000).is_err());
    }
}
