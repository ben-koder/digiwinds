//! The pieces that show what the instruments can do: `demos/*.json`, played by simulated players.
//! The first of them, the **lead**, plays the part's own sound, so that the listener can change
//! the instrument while the music goes on, or take over the tune. The others, the **band**, have
//! voices of their own, mixed into the part.
//!
//! A line is written in words: a note `C#5` with the octave, then marks (`.` short, `-` held to
//! its end, `>` accent, `/` from below, `\` falling off at its end) and `:` with its beats, which
//! hold until the next one that says; `r` rests. Slurs stand in `( )`, `|` must fall on a bar line,
//! `pp` to `ff` set the loudness and `<` moves to the next one gradually. `@name` stands for a
//! phrase of the piece.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use digiwinds_core::render::{Renderer, Voice};
use serde::Deserialize;
use serde_json::json;

use crate::document;
use crate::library::{Library, Origin, Sound};
use crate::player::{Manner, Note, Player, Random, STEP_S};

const PIECES: [&str; 3] = [
    include_str!("../../../demos/morning-mood.json"),
    include_str!("../../../demos/saints.json"),
    include_str!("../../../demos/aura-lee.json"),
];
/// What strikes the time. They are no instruments to choose, so the library does not have them.
const SOUNDS: [&str; 2] =
    [include_str!("../../../demos/sounds/brush.json"), include_str!("../../../demos/sounds/drum.json")];
/// The tongue closes this long before the next note.
const TONGUE_S: f32 = 0.028;
/// A phrase ends this much early, for a breath.
const BREATH_S: f32 = 0.06;
const TAPER_S: f32 = 0.09;
/// Players are not together to the millisecond.
const LOOSE_S: f32 = 0.007;
/// What still sounds after the last note.
const TAIL_S: f32 = 1.5;
/// The lead takes the tune back once the listener has not played for this long.
const BACK_S: f32 = 2.0;
/// Beats between two entries of the table of times.
const GRAIN: f64 = 1.0 / 48.0;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Piece {
    format: String,
    version: u32,
    pub id: String,
    kind: String,
    pub title: String,
    composer: String,
    about: String,
    rights: String,
    /// Sounds that suit the lead; the first is the one to begin with.
    pub suggested: Vec<String>,
    beats_per_bar: f64,
    /// Beats per minute from a beat on, moving evenly to the next.
    tempo: Vec<(f64, f64)>,
    /// Where the second half of a beat begins; without it, in the middle.
    #[serde(default = "straight")]
    swing: f64,
    looseness: f32,
    #[serde(default)]
    phrases: BTreeMap<String, Vec<String>>,
    lead: Vec<String>,
    band: Vec<Chair>,
}

fn straight() -> f64 {
    0.5
}

/// One of the band.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Chair {
    name: String,
    sound: String,
    gain: f32,
    /// -1 (left) to 1.
    pan: f32,
    /// A struck instrument: how fast it dies away, in seconds.
    strike: Option<f32>,
    notes: Vec<String>,
}

fn parse(text: &str) -> Result<Piece, String> {
    let piece: Piece = serde_json::from_str(text).map_err(|e| e.to_string())?;
    match (piece.format.as_str(), piece.version) {
        ("digiwinds-piece", 1) => Ok(piece),
        (format, version) => Err(format!("{format} {version} is not a piece this program reads")),
    }
}

/// The pieces that come with DigiWinds.
pub fn pieces() -> &'static [Piece] {
    static READ: OnceLock<Vec<Piece>> = OnceLock::new();
    READ.get_or_init(|| {
        // They are part of the program: a test reads them all.
        PIECES.iter().map(|text| parse(text).unwrap_or_else(|e| panic!("a piece: {e}"))).collect()
    })
}

/// What a client needs to offer them.
pub fn list() -> serde_json::Value {
    pieces()
        .iter()
        .map(|p| {
            json!({
                "id": p.id,
                "kind": p.kind,
                "title": p.title,
                "composer": p.composer,
                "about": p.about,
                "rights": p.rights,
                "suggested": p.suggested,
                "band": p.band.iter().map(|c| &c.name).collect::<Vec<_>>(),
            })
        })
        .collect()
}

/// A note of a line at its time, in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Event {
    at: f32,
    /// Where the player lets go, unless the next note is slurred to it.
    until: Option<f32>,
    note: Note,
    /// Semitones it falls at its end.
    fall: f32,
    /// The first note after a rest.
    begins: bool,
}

struct Written {
    beat: f64,
    beats: f64,
    pitch: u8,
    slur: bool,
    marks: String,
    loud: f32,
}

fn pitch(word: &str) -> Option<u8> {
    let mut chars = word.chars();
    let step = match chars.next()? {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let rest = chars.as_str();
    let (alter, octave) = match rest.as_bytes().first()? {
        b'#' => (1, &rest[1..]),
        b'b' => (-1, &rest[1..]),
        _ => (0, rest),
    };
    let octave: i32 = octave.parse().ok()?;
    u8::try_from((octave + 1) * 12 + step + alter).ok().filter(|p| *p < 128)
}

fn loudness(word: &str) -> Option<f32> {
    const NAMES: [(&str, f32); 6] = [("pp", 0.24), ("p", 0.36), ("mp", 0.48), ("mf", 0.6), ("f", 0.74), ("ff", 0.88)];
    NAMES.iter().find(|n| n.0 == word).map(|n| n.1)
}

impl Piece {
    /// The words of a line, with its phrases put in.
    fn words<'a>(&'a self, line: &'a [String]) -> Result<Vec<&'a str>, String> {
        let mut out = Vec::new();
        for part in line {
            match part.strip_prefix('@') {
                Some(name) => {
                    let phrase = self.phrases.get(name).ok_or_else(|| format!("there is no phrase {name}"))?;
                    out.extend(phrase.iter().flat_map(|p| p.split_whitespace()));
                }
                None => out.extend(part.split_whitespace()),
            }
        }
        Ok(out)
    }

    /// The notes of a line, and its length in beats.
    fn read(&self, line: &[String]) -> Result<(Vec<Written>, f64), String> {
        let mut notes: Vec<Written> = Vec::new();
        let (mut beat, mut beats, mut loud) = (0.0f64, 1.0f64, 0.6f32);
        // Inside a slur, and past its first note.
        let (mut inside, mut going) = (false, false);
        // Where a gradual change began: the note it starts with and the loudness there.
        let mut change: Option<(usize, f64, f32)> = None;
        for word in self.words(line)? {
            let bad = || format!("{}: \"{word}\" in bar {}", self.id, (beat / self.beats_per_bar) as u32 + 1);
            match word {
                "|" => {
                    let bars = beat / self.beats_per_bar;
                    if (bars - bars.round()).abs() > 1e-6 {
                        return Err(format!("{}: a bar line at beat {beat:.2}", self.id));
                    }
                }
                "(" => (inside, going) = (true, false),
                ")" => (inside, going) = (false, false),
                "<" => change = Some((notes.len(), beat, loud)),
                _ => {
                    if let Some(level) = loudness(word) {
                        if let Some((from, start, was)) = change.take() {
                            for note in &mut notes[from..] {
                                let x = ((note.beat - start) / (beat - start).max(1e-9)) as f32;
                                note.loud = was + (level - was) * x;
                            }
                        }
                        loud = level;
                        continue;
                    }
                    let (what, length) = word.split_once(':').map_or((word, None), |(w, l)| (w, Some(l)));
                    if let Some(length) = length {
                        beats = length.parse().ok().filter(|b| *b > 0.0).ok_or_else(bad)?;
                    }
                    if what == "r" {
                        going = false;
                    } else {
                        let name = what.trim_end_matches(['.', '-', '>', '/', '\\']);
                        let pitch = pitch(name).ok_or_else(bad)?;
                        let marks = what[name.len()..].to_string();
                        notes.push(Written { beat, beats, pitch, slur: inside && going, marks, loud });
                        going = inside;
                    }
                    beat += beats;
                }
            }
        }
        Ok((notes, beat))
    }

    /// The seconds at every [`GRAIN`] of a beat, up to `beats`.
    fn times(&self, beats: f64) -> Vec<f64> {
        let bpm = |beat: f64| {
            let after = self.tempo.iter().position(|t| t.0 > beat).unwrap_or(self.tempo.len());
            match (after.checked_sub(1).map(|i| self.tempo[i]), self.tempo.get(after)) {
                (Some((b0, t0)), Some(&(b1, t1))) => t0 + (t1 - t0) * (beat - b0) / (b1 - b0),
                (Some((_, t)), None) | (None, Some(&(_, t))) => t,
                (None, None) => 120.0,
            }
        };
        let mut now = 0.0;
        (0..=(beats / GRAIN).ceil() as usize + 1)
            .map(|i| {
                let at = now;
                now += GRAIN * 60.0 / bpm(i as f64 * GRAIN);
                at
            })
            .collect()
    }

    /// A line as somebody plays it, and its length in seconds.
    fn perform(&self, line: &[String], seed: u32) -> Result<(Vec<Event>, f32), String> {
        let (notes, beats) = self.read(line)?;
        let times = self.times(beats);
        let seconds = |beat: f64| {
            let (whole, part) = (beat.floor(), beat.fract());
            let swung = match part < 0.5 {
                true => part * 2.0 * self.swing,
                false => self.swing + (part - 0.5) * 2.0 * (1.0 - self.swing),
            };
            let x = (whole + swung) / GRAIN;
            let i = (x as usize).min(times.len() - 2);
            (times[i] + (times[i + 1] - times[i]) * (x - i as f64)) as f32
        };
        let mut random = Random::new(seed);
        let mut out: Vec<Event> = Vec::with_capacity(notes.len());
        for (i, note) in notes.iter().enumerate() {
            let has = |mark: char| note.marks.contains(mark);
            let next = notes.get(i + 1);
            let end = note.beat + note.beats;
            let rests = next.is_none_or(|n| n.beat > end + 1e-6);
            let begins = i == 0 || notes[i - 1].beat + notes[i - 1].beats < note.beat - 1e-6;
            let start = seconds(note.beat);
            // Slurred notes come evenly; the others when the tongue is ready.
            let loose = if note.slur { 0.3 } else { 1.0 } * LOOSE_S * (2.0 * random.unit() - 1.0);
            let length = seconds(end) - start;
            let until = match (has('.'), rests, next) {
                (true, ..) => Some(start + (0.55 * length).min(0.16)),
                (_, true, _) if has('-') => Some(start + length - TONGUE_S),
                (_, true, _) => Some(start + length - BREATH_S.min(0.25 * length)),
                (_, _, Some(n)) if n.slur => None,
                // The jazz player leaves no gap on the way to the off-beat, but tongues it.
                _ => Some(start + length - TONGUE_S),
            };
            // A little more on the first beat of a bar and at the height of a line.
            let down = (note.beat / self.beats_per_bar).fract().abs() < 1e-6;
            let around = &notes[i.saturating_sub(4)..(i + 5).min(notes.len())];
            let mean = around.iter().map(|n| f32::from(n.pitch)).sum::<f32>() / around.len() as f32;
            let height = (f32::from(note.pitch) - mean).clamp(-7.0, 7.0) * 0.007;
            let loud = note.loud + height + if down { 0.03 } else { 0.0 } + 0.03 * (random.unit() - 0.5);
            out.push(Event {
                at: (start + loose).max(0.0),
                until,
                note: Note {
                    pitch: note.pitch,
                    loud: (loud + if has('>') { 0.05 } else { 0.0 }).clamp(0.0, 1.0),
                    slur: note.slur,
                    accent: if has('>') { 0.7 } else { 0.0 },
                    scoop: if has('/') { 0.9 } else { 0.0 },
                    length,
                },
                fall: if has('\\') { 5.0 } else { 0.0 },
                begins,
            });
        }
        Ok((out, seconds(beats)))
    }

    /// Prepares the piece at a sample rate, away from the audio thread; `alone` leaves out the band.
    pub fn prepare(&self, library: &Library, rate: f32, alone: bool) -> Result<Performance, String> {
        let (lead, seconds) = self.perform(&self.lead, 1)?;
        let mut band = Vec::with_capacity(self.band.len());
        for (i, chair) in self.band.iter().enumerate().filter(|_| !alone) {
            let sound = sound(library, &chair.sound)?;
            let seed = i as u32 + 2;
            let mut player = Player::new(Manner::of(&sound), seed);
            player.looseness = self.looseness;
            player.strike = chair.strike;
            let (l, r) = ((1.0 - chair.pan).min(1.0), (1.0 + chair.pan).min(1.0));
            band.push(Bandsman {
                renderer: Renderer::new(rate, Voice::prepare(&sound.model, rate)),
                player,
                reader: Reader::new(self.perform(&chair.notes, seed)?.0),
                gain: [chair.gain * l, chair.gain * r],
            });
        }
        Ok(Performance {
            lead: Reader::new(lead),
            looseness: self.looseness,
            band,
            time: 0.0,
            seconds: seconds + TAIL_S,
            resting: false,
            idle_s: 0.0,
            fade: 1.0,
            level: 1.0,
            level_to: 1.0,
            stopping: false,
        })
    }
}

fn sound(library: &Library, id: &str) -> Result<Sound, String> {
    if let Some((_, sound)) = library.find(id) {
        return Ok(sound.clone());
    }
    for text in SOUNDS {
        let sound = document::parse(text).map_err(|e| e.to_string())?.into_sound(Origin::Factory);
        if sound.id == id {
            return Ok(sound);
        }
    }
    Err(format!("there is no sound {id}"))
}

/// Somebody reading a line.
struct Reader {
    line: Vec<Event>,
    next: usize,
    /// When to let go of the note that sounds.
    until: Option<(f32, f32, bool)>,
    /// Semitones the phrase is moved by.
    shift: i32,
}

impl Reader {
    fn new(line: Vec<Event>) -> Self {
        Self { line, next: 0, until: None, shift: 0 }
    }

    /// A note is due.
    fn due(&self, now: f32) -> bool {
        self.line.get(self.next).is_some_and(|e| e.at <= now)
    }

    /// Finds the octave for the notes from `from` to the next rest: the one of the whole line,
    /// unless that is out of reach here.
    fn place(&mut self, from: usize, manner: &Manner) {
        let whole = manner.octaves(self.line.iter().map(|e| e.note.pitch));
        let end = self.line.iter().skip(from + 1).position(|e| e.begins).map_or(self.line.len(), |n| from + 1 + n);
        let phrase = &self.line[from.min(end)..end];
        let reach = |shift: i32| {
            let of = |e: &Event| {
                (i32::from(manner.low)..=i32::from(manner.high)).contains(&(shift + i32::from(e.note.pitch)))
            };
            phrase.iter().all(of)
        };
        self.shift = [0, -12, 12, -24, 24].into_iter().map(|s| whole + s).find(|s| reach(*s)).unwrap_or(whole);
    }

    /// Tells the player what is due.
    fn read(&mut self, now: f32, player: &mut Player) {
        while let Some(event) = self.line.get(self.next).copied().filter(|e| e.at <= now) {
            if event.begins {
                self.place(self.next, &player.manner);
            }
            let pitch = match player.strike {
                Some(_) => event.note.pitch,
                None => player.manner.fold(self.shift + i32::from(event.note.pitch)),
            };
            player.play(Note { pitch, ..event.note });
            let rests = self.line.get(self.next + 1).is_none_or(|n| n.begins);
            self.until = event.until.map(|t| (t, event.fall, rests));
            self.next += 1;
        }
        if let Some((_, fall, rests)) = self.until.filter(|u| u.0 <= now) {
            self.until = None;
            match (fall > 0.0, rests) {
                (true, _) => player.release(0.28, fall),
                (_, true) => player.release(TAPER_S, 0.0),
                // The tongue stops the note, for the next one.
                _ => player.release(0.012, 0.0),
            }
        }
    }

    /// Lets notes go by unplayed.
    fn skip(&mut self, now: f32) {
        while self.due(now) {
            self.next += 1;
        }
        self.until = None;
    }
}

struct Bandsman {
    renderer: Renderer,
    player: Player,
    reader: Reader,
    gain: [f32; 2],
}

/// What the lead does at a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lead {
    /// Reads on; with a note that is due now.
    Plays {
        due: bool,
    },
    /// Takes the tune back from the listener, with the note that is due now.
    Returns,
    Rests,
}

/// A piece being played: prepared by [`Piece::prepare`], and on the audio thread from then on.
pub struct Performance {
    lead: Reader,
    pub looseness: f32,
    band: Vec<Bandsman>,
    time: f32,
    seconds: f32,
    /// The listener has the tune.
    resting: bool,
    /// Seconds since the listener last played.
    idle_s: f32,
    fade: f32,
    /// Gain of the band beside the lead, and where it is going.
    level: f32,
    level_to: f32,
    stopping: bool,
}

impl Performance {
    /// Moves on by one step; `listener` is playing just now.
    pub fn step(&mut self, listener: bool) -> Lead {
        self.time += STEP_S;
        for man in &mut self.band {
            let Bandsman { renderer, player, reader, .. } = man;
            if !self.stopping {
                reader.read(self.time, player);
            }
            player.step(STEP_S, |v| renderer.apply(v));
        }
        let due = self.lead.due(self.time);
        if !self.resting {
            return Lead::Plays { due };
        }
        self.idle_s = if listener { 0.0 } else { self.idle_s + STEP_S };
        let begins = self.lead.line.get(self.lead.next).is_some_and(|e| e.begins);
        if due && begins && self.idle_s > BACK_S {
            self.resting = false;
            return Lead::Returns;
        }
        self.lead.skip(self.time);
        Lead::Rests
    }

    /// Tells the lead's player what is due.
    pub fn lead(&mut self, player: &mut Player) {
        if !self.stopping {
            self.lead.read(self.time, player);
        }
    }

    /// The lead changed instruments: a note already sounding moves to the new one's octave.
    pub fn replace(&mut self, player: &Player) -> Option<u8> {
        let last = self.lead.next.checked_sub(1)?;
        let from = (0..=last).rev().find(|&i| self.lead.line[i].begins).unwrap_or(0);
        self.lead.place(from, &player.manner);
        Some(player.manner.fold(self.lead.shift + i32::from(self.lead.line[last].note.pitch)))
    }

    /// The listener takes the tune.
    pub fn yield_lead(&mut self) {
        self.resting = true;
        self.idle_s = 0.0;
    }

    pub fn resting(&self) -> bool {
        self.resting
    }

    /// Sets the gain of the band beside the lead, at once if it has not begun.
    pub fn set_band(&mut self, gain: f32) {
        self.level_to = gain;
        if self.time == 0.0 {
            self.level = gain;
        }
    }

    pub fn stop(&mut self) {
        self.stopping = true;
    }

    pub fn stopping(&self) -> bool {
        self.stopping
    }

    pub fn ended(&self) -> bool {
        self.time >= self.seconds || self.fade <= 0.0
    }

    /// Seconds played.
    pub fn time(&self) -> f32 {
        self.time
    }

    pub fn seconds(&self) -> f32 {
        self.seconds
    }

    /// Adds the band to `left` and `right`.
    pub fn render(&mut self, left: &mut [f32], right: &mut [f32]) {
        const CHUNK: usize = 128;
        /// Seconds a stopped piece takes to fade.
        const FADE_S: f32 = 0.25;
        for (left, right) in left.chunks_mut(CHUNK).zip(right.chunks_mut(CHUNK)) {
            let n = left.len();
            // A seventh of the way each time: a few hundredths of a second, without a step to hear.
            let next = self.level + (self.level_to - self.level) / 7.0;
            let (level, step) = (self.level, (next - self.level) / n as f32);
            self.level = next;
            for man in &mut self.band {
                let [mut l, mut r] = [[0.0f32; CHUNK]; 2];
                man.renderer.render(&mut l[..n], &mut r[..n]);
                let [gl, gr] = man.gain.map(|g| g * self.fade);
                let level = |i: usize| level + step * i as f32;
                left.iter_mut().zip(&l).enumerate().for_each(|(i, (out, x))| *out += gl * level(i) * x);
                right.iter_mut().zip(&r).enumerate().for_each(|(i, (out, x))| *out += gr * level(i) * x);
            }
            if self.stopping {
                let rate = self.band.first().map_or(48_000.0, |m| m.renderer.sample_rate());
                self.fade = (self.fade - n as f32 / (FADE_S * rate)).max(0.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_piece_can_be_played_and_its_lines_end_together() {
        let library = Library::factory();
        assert_eq!(pieces().len(), 3);
        for piece in pieces() {
            assert!(piece.rights.contains("public domain"), "{}", piece.id);
            for id in &piece.suggested {
                assert!(library.find(id).is_some(), "{}: no sound {id}", piece.id);
            }
            let (notes, beats) = piece.read(&piece.lead).unwrap();
            assert!(notes.len() > 60);
            for chair in &piece.band {
                let (_, length) = piece.read(&chair.notes).unwrap_or_else(|e| panic!("{}: {e}", chair.name));
                // An answering voice may be done before the others.
                assert!(length <= beats + 1e-6, "{}, {}: {length} of {beats} beats", piece.id, chair.name);
                assert!(
                    (length - beats).abs() < 1e-6 || chair.name == "Oboe",
                    "{}, {}: {length} of {beats}",
                    piece.id,
                    chair.name
                );
            }
            let performance = piece.prepare(&library, 48_000.0, false).unwrap();
            assert!((60.0..100.0).contains(&performance.seconds), "{}: {} s", piece.id, performance.seconds);
        }
    }

    fn piece(lead: &str) -> Piece {
        serde_json::from_value(json!({
            "format": "digiwinds-piece", "version": 1, "id": "test", "kind": "", "title": "", "composer": "",
            "about": "", "rights": "", "suggested": [], "beatsPerBar": 4, "tempo": [[0, 60]], "looseness": 0,
            "lead": [lead], "band": [],
        }))
        .unwrap()
    }

    #[test]
    fn a_line_is_read_as_written() {
        let line = |text: &str| piece(text).read(&piece(text).lead);
        let (notes, beats) = line("p ( C#4:1 Eb4 ) r:.5 B3>/:1.5 |").unwrap();
        assert_eq!(beats, 4.0);
        let of = |n: &Written| (n.beat, n.pitch, n.slur, n.marks.clone());
        assert_eq!(
            notes.iter().map(of).collect::<Vec<_>>(),
            [(0.0, 61, false, "".into()), (1.0, 63, true, "".into()), (2.5, 59, false, ">/".into())]
        );
        // Growing from p to f.
        let (notes, _) = line("p < C4:1 C4 f C4").unwrap();
        assert!(notes.windows(2).all(|n| n[1].loud > n[0].loud));
        for wrong in ["C4:1 |", "H4:1", "C4:x", "C44:1"] {
            assert!(line(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn swing_and_tempo_move_the_notes() {
        let mut piece = piece("C4:.5 C4 C4 C4 C4:2 |");
        let at = |piece: &Piece| piece.perform(&piece.lead, 1).unwrap().0.iter().map(|e| e.at).collect::<Vec<_>>();
        let close = |a: Vec<f32>, b: [f32; 5]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.02);
        assert!(close(at(&piece), [0.0, 0.5, 1.0, 1.5, 2.0]));
        piece.swing = 0.66;
        assert!(close(at(&piece), [0.0, 0.66, 1.0, 1.66, 2.0]));
        piece.tempo = vec![(0.0, 120.0)];
        assert!(close(at(&piece), [0.0, 0.33, 0.5, 0.83, 1.0]));
    }
}
