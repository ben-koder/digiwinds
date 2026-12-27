//! Does an instrument stay on the note it is asked for? Plays a fixed set of gestures (held
//! notes, a swell, slurs, repeated tonguing) and measures what a player would call instability:
//! notes that speak late or not at all, sit on the wrong partial, warble, or jump.
//!
//! A steady-spectrum fit cannot see any of this: it measures the last 0.3 s of a held note.
//! Works on any [`Instrument`], and needs no recording.

use super::note::{measure, rms, square_distance, to_db, yin, Note};
use super::onset::{analyze_onset, surge_db, Onset};
use super::par;
use super::phrase::ARTICULATED_DB;
use crate::synth::midi_hz;
use crate::Instrument;

const SR: f32 = 48_000.0;
/// Pitch frame and hop. The frame grows with the period on low notes.
const HOP_S: f32 = 0.01;
const FRAME_S: f32 = 0.02;
/// Quieter than this is not a note.
const SOUNDING_DB: f32 = -50.0;
/// Within this of the note asked for, the instrument is on it.
const ON_NOTE_CENTS: f32 = 60.0;
/// Further below the level it settles at, a note has not arrived yet.
const ARRIVED_DB: f32 = -10.0;
/// The pitch must hold this long to count as reached.
const LOCK_S: f32 = 0.05;
const HOLD_S: f32 = 1.2;
/// The steady part of a held note begins here.
const STEADY_S: f32 = 0.6;
const SWELL_S: f32 = 2.4;
const SLUR_S: f32 = 0.45;
/// The dip of a slur is over by then.
const DIP_S: f32 = 0.25;
/// Longer on low notes, by the same allowance as [`late_ms`].
const TONGUE_S: f32 = 0.16;
const TONGUE_GAP_S: f32 = 0.05;
/// Later than this and the note is heard to speak late.
const LATE_MS: f32 = 90.0;
const MISTUNED_CENTS: f32 = 25.0;
const WARBLE_CENTS: f32 = 12.0;
const WOBBLE_DB: f32 = 1.5;
/// Energy midway between the harmonics: a subharmonic or a multiphonic.
const ROUGH_DB: f32 = -18.0;
/// A level step between neighbouring frames of a smooth swell.
const JUMP_DB: f32 = 6.0;
/// Two neighbouring notes blown alike: a larger step means that the tube or the valve sounds in
/// two different ways, and flips between them.
const STEP_DB: f32 = 4.0;
/// Blown harder, a note may be this much quieter by accident.
const FADE_DB: f32 = 0.5;
const HELD_BREATHS: [u8; 5] = [25, 45, 70, 95, 120];
/// Blown a little harder, a note may shift by this much.
const SHIFT_CENTS: f32 = 15.0;
const STEP_BREATHS: [u8; 2] = [45, 95];
/// How starts differ: breath, how long it takes to rise, and from the first breath to the note-on (a
/// wind controller takes 7 to 13 ms).
const START_BREATHS: [u8; 3] = [30, 70, 115];
const START_RISES_MS: [f32; 3] = [0.0, 50.0, 150.0];
const START_MOMENTS_MS: [f32; 3] = [4.0, 9.0, 14.0];
/// What sounded until shortly before: nothing, or a note this far away.
const START_AFTER: [Option<i32>; 3] = [None, Some(7), Some(-12)];
const SLURS: [i32; 8] = [-12, -7, -4, -2, 2, 4, 7, 12];

/// 0 up to `lo`, 1 from `hi`.
fn ramp(x: f32, lo: f32, hi: f32) -> f32 {
    ((x - lo) / (hi - lo)).clamp(0.0, 1.0)
}

/// A note may take this long to be reached: longer when it is low.
pub(super) fn late_ms(note: u8) -> f32 {
    LATE_MS + 3000.0 / midi_hz(note as f32)
}

/// Strain of reaching a note after `ms`: from well inside the limit to twice it.
fn late_strain(ms: Option<f32>, limit: f32) -> f32 {
    ms.map_or(1.0, |ms| ramp(ms, 0.3 * limit, 2.0 * limit))
}

/// What went wrong, and how often it could have.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Tally {
    pub failed: usize,
    pub tried: usize,
    /// How close each try came to failing, 0..1, summed: what a search can descend on.
    pub strain: f32,
}

impl Tally {
    fn add(&mut self, failed: bool, strain: f32) {
        self.failed += failed as usize;
        self.tried += 1;
        self.strain += strain;
    }

    pub fn share(&self) -> f32 {
        self.failed as f32 / self.tried.max(1) as f32
    }
}

/// One held note.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Held {
    pub note: u8,
    pub breath: u8,
    /// From the note-on until the pitch holds; `None` = never.
    pub speaks_ms: Option<f32>,
    /// Error of the steady part, and its spread over time.
    pub cents: f32,
    pub warble_cents: f32,
    pub level_db: f32,
    /// How far the attack rises above the steady level.
    pub surge_db: f32,
    pub wobble_db: f32,
    pub rough_db: f32,
    pub onset: Option<Onset>,
}

impl Held {
    pub fn silent(&self) -> bool {
        self.level_db < SOUNDING_DB
    }

    /// In a few words; empty = nothing.
    pub fn faults(&self) -> Vec<&'static str> {
        if self.silent() {
            return vec!["silent"];
        }
        let mut out = Vec::new();
        match self.speaks_ms {
            None => out.push("wrong note"),
            Some(ms) if ms > late_ms(self.note) => out.push("speaks late"),
            _ => {}
        }
        if self.speaks_ms.is_some() && self.cents.abs() > MISTUNED_CENTS {
            out.push("out of tune");
        }
        if self.warble_cents > WARBLE_CENTS || self.wobble_db > WOBBLE_DB {
            out.push("warbles");
        }
        if self.rough_db > ROUGH_DB {
            out.push("rough");
        }
        out
    }
}

/// One way to start a note, and what became of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Start {
    pub note: u8,
    pub breath: u8,
    pub rise_ms: f32,
    /// The note that had just ended, if any.
    pub after: Option<u8>,
    /// From the note-on until the pitch holds; `None` = never, or not to the end.
    pub speaks_ms: Option<f32>,
}

impl Start {
    /// As long as a tongued note may take, and more the slower the breath rises: a soft start is meant
    /// to come in softly. What matters is that the note arrives.
    fn limit_ms(&self) -> f32 {
        late_ms(self.note) + 1.5 * self.rise_ms
    }

    pub fn missed(&self) -> bool {
        self.speaks_ms.is_none_or(|ms| ms > self.limit_ms())
    }
}

/// One slur or repeated tonguing that did not arrive.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Miss {
    pub from: u8,
    pub to: u8,
    pub breath: u8,
}

#[derive(Debug, Clone, Default)]
pub struct Stability {
    pub held: Vec<Held>,
    pub late: Tally,
    pub wrong: Tally,
    pub mistuned: Tally,
    pub warbling: Tally,
    pub rough: Tally,
    /// Blown harder, a note must not get quieter.
    pub fading: Tally,
    /// Blown harder, a note must not jump to another tuning.
    pub shifts: Tally,
    /// Pairs of neighbouring notes that are not equally loud.
    pub steps: Tally,
    /// Frames of the swells away from the note, and swells with a jump in level.
    pub swell_off: Tally,
    pub swell_jumps: Tally,
    pub slurs: Tally,
    pub missed_slurs: Vec<Miss>,
    /// Interval and level dip (dB below the two notes) of every slur.
    pub dips: Vec<(i32, f32)>,
    pub repeats: Tally,
    pub missed_repeats: Vec<Miss>,
    /// Notes begun softly and loudly, suddenly and slowly, from silence and after another note.
    pub starts: Tally,
    pub missed_starts: Vec<Start>,
}

impl Stability {
    /// Mean failure rate over the kinds of failure, in percent: 0 = always on the note.
    pub fn score(&self) -> f32 {
        let all = self.tallies();
        100.0 * all.iter().map(|(_, t)| t.share()).sum::<f32>() / all.len() as f32
    }

    /// The same as a smooth measure: how close to failing, in percent.
    pub fn strain(&self) -> f32 {
        let all = self.tallies();
        100.0 * all.iter().map(|(_, t)| t.strain / t.tried.max(1) as f32).sum::<f32>() / all.len() as f32
    }

    pub fn tallies(&self) -> [(&'static str, Tally); 13] {
        [
            ("wrong or silent", self.wrong),
            ("speaks late", self.late),
            ("out of tune", self.mistuned),
            ("warbles", self.warbling),
            ("rough", self.rough),
            ("quieter blown harder", self.fading),
            ("shifts when blown harder", self.shifts),
            ("steps to the next note", self.steps),
            ("off the note in a swell", self.swell_off),
            ("jumps in a swell", self.swell_jumps),
            ("slurs missed", self.slurs),
            ("repeats missed", self.repeats),
            ("starts missed", self.starts),
        ]
    }

    /// RMS difference of the slur dips from recorded ones, given for steps, leaps and octaves;
    /// a slur that breaks off counts as 20 dB.
    pub fn dip_error_db(&self, recorded: [f32; 3]) -> f32 {
        let error = |&(interval, dip): &(i32, f32)| {
            let class = match interval.abs() {
                1..=2 => 0,
                3..=11 => 1,
                _ => 2,
            };
            (dip - recorded[class]).clamp(-20.0, 20.0).powi(2)
        };
        (self.dips.iter().map(error).sum::<f32>() / self.dips.len().max(1) as f32).sqrt()
    }

    pub fn merge(&mut self, other: Stability) {
        let sum = |a: &mut Tally, b: Tally| {
            a.failed += b.failed;
            a.tried += b.tried;
            a.strain += b.strain;
        };
        sum(&mut self.late, other.late);
        sum(&mut self.wrong, other.wrong);
        sum(&mut self.mistuned, other.mistuned);
        sum(&mut self.warbling, other.warbling);
        sum(&mut self.rough, other.rough);
        sum(&mut self.fading, other.fading);
        sum(&mut self.steps, other.steps);
        sum(&mut self.shifts, other.shifts);
        sum(&mut self.swell_off, other.swell_off);
        sum(&mut self.swell_jumps, other.swell_jumps);
        sum(&mut self.slurs, other.slurs);
        sum(&mut self.repeats, other.repeats);
        sum(&mut self.starts, other.starts);
        self.held.extend(other.held);
        self.dips.extend(other.dips);
        self.missed_slurs.extend(other.missed_slurs);
        self.missed_repeats.extend(other.missed_repeats);
        self.missed_starts.extend(other.missed_starts);
    }
}

fn play(inst: &mut dyn Instrument, seconds: f32) -> Vec<f32> {
    let mut buf = vec![0.0; (seconds * SR) as usize];
    inst.render(&mut buf);
    buf
}

/// Pitch (cents from `note`) and level of each frame; no pitch where it is silent.
fn track(x: &[f32], note: u8) -> Vec<(Option<f32>, f32)> {
    let hz = midi_hz(note as f32);
    // Search no lower than a 12th below: a third of the pitch is already the wrong note.
    let tau_max = ((3.1 * SR / hz) as usize).min((SR / 25.0) as usize);
    let frame = ((FRAME_S * SR) as usize).max((2.0 * SR / hz) as usize) + tau_max;
    (0..x.len().saturating_sub(frame))
        .step_by((HOP_S * SR) as usize)
        .map(|at| {
            let seg = &x[at..at + frame];
            let level = to_db(rms(seg));
            let cents = (level > SOUNDING_DB).then(|| period(seg, tau_max)).flatten();
            (cents.map(|tau| 1200.0 * (SR / tau / hz).log2()), level)
        })
        .collect()
}

/// The YIN period of a frame.
fn period(x: &[f32], tau_max: usize) -> Option<f32> {
    // 24 kHz is plenty for a fundamental, and four times cheaper.
    let half: Vec<f32> = x.chunks_exact(2).map(|p| 0.5 * (p[0] + p[1])).collect();
    let tau_max = tau_max / 2;
    let n = half.len().checked_sub(tau_max + 1)?;
    let mut d = vec![0.0f32; tau_max + 1];
    let mut running = 0.0;
    for tau in 1..=tau_max {
        let sum = square_distance(&half[..n], &half[tau..tau + n]);
        running += sum;
        d[tau] = if running > 0.0 { sum * tau as f32 / running } else { 1.0 };
    }
    d[0] = 1.0;
    let mut tau = 8.min(tau_max);
    while tau < tau_max && d[tau] >= 0.15 {
        tau += 1;
    }
    if tau >= tau_max {
        return None;
    }
    while tau + 1 < tau_max && d[tau + 1] < d[tau] {
        tau += 1;
    }
    let (a, b, c) = (d[tau - 1], d[tau], d[tau + 1]);
    let curve = a - 2.0 * b + c;
    let shift = if curve > 0.0 { (0.5 * (a - c) / curve).clamp(-1.0, 1.0) } else { 0.0 };
    Some(2.0 * (tau as f32 + shift))
}

/// The level a gesture settles at: the median of its last 100 ms.
fn settled_db(track: &[(Option<f32>, f32)]) -> f32 {
    super::median(track.iter().rev().take((0.1 / HOP_S) as usize).map(|f| f.1))
}

/// Milliseconds until the note is there, in pitch and in level, and stays for [`LOCK_S`].
fn lock_ms(track: &[(Option<f32>, f32)]) -> Option<f32> {
    let run = (LOCK_S / HOP_S) as usize;
    let loud = settled_db(track) + ARRIVED_DB;
    let on = |f: &(Option<f32>, f32)| f.1 > loud && f.0.is_some_and(|c| c.abs() < ON_NOTE_CENTS);
    track.windows(run).position(|w| w.iter().all(on)).map(|i| i as f32 * HOP_S * 1000.0)
}

fn spread(values: &[f32]) -> f32 {
    let n = values.len().max(1) as f32;
    let mean = values.iter().sum::<f32>() / n;
    (values.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / n).sqrt()
}

fn held(inst: &mut dyn Instrument, note: u8, breath: u8) -> Held {
    inst.reset();
    inst.midi(0xb0, 2, breath);
    play(inst, 0.009);
    inst.midi(0x90, note, 100);
    let x = play(inst, HOLD_S);
    let track = track(&x, note);
    let steady = &x[(STEADY_S * SR) as usize..];
    let tail = &track[((STEADY_S / HOP_S) as usize).min(track.len())..];
    let pitches: Vec<f32> = tail.iter().filter_map(|f| f.0).collect();
    let levels: Vec<f32> = tail.iter().map(|f| f.1).collect();
    let cents = super::median(pitches.iter().copied());
    // The last word is the steady part's: a note that locks and then slips is a wrong note.
    let stays = !pitches.is_empty() && cents.abs() < 2.0 * ON_NOTE_CENTS && pitches.len() * 10 >= tail.len() * 9;
    let f0 = yin(&steady[..8192.min(steady.len())], SR).unwrap_or(midi_hz(note as f32));
    let near = (1200.0 * (f0 / midi_hz(note as f32)).log2()).abs() < 2.0 * ON_NOTE_CENTS;
    let spectrum = measure(steady, SR, if near { f0 } else { midi_hz(note as f32) }, 8000.0);
    Held {
        note,
        breath,
        speaks_ms: lock_ms(&track).filter(|_| stays),
        cents,
        warble_cents: spread(&pitches),
        level_db: to_db(rms(steady)),
        surge_db: surge_db(&x, SR, 0, midi_hz(note as f32), rms(steady)),
        wobble_db: spread(&levels),
        rough_db: spectrum.noise_to_tone_db(),
        onset: analyze_onset(
            &x,
            SR,
            &Note {
                start: 0,
                end: x.len(),
                pitch: f32::from(note),
                attack_ms: 0.0,
                background_to_tone_db: f32::NEG_INFINITY,
                spectrum,
            },
        ),
    }
}

/// Level of the steady part of a held note.
fn steady_db(inst: &mut dyn Instrument, note: u8, breath: u8) -> f32 {
    inst.reset();
    inst.midi(0xb0, 2, breath);
    play(inst, 0.009);
    inst.midi(0x90, note, 100);
    play(inst, STEADY_S);
    to_db(rms(&play(inst, 0.3)))
}

/// One breath from nothing to full and back on a single note.
fn swell(inst: &mut dyn Instrument, note: u8, out: &mut Stability) {
    inst.reset();
    inst.midi(0xb0, 2, 12);
    inst.midi(0x90, note, 100);
    let steps = (SWELL_S / HOP_S) as usize;
    let mut x = Vec::new();
    for i in 0..steps {
        let up = 1.0 - (2.0 * i as f32 / steps as f32 - 1.0).abs();
        inst.midi(0xb0, 2, (12.0 + 115.0 * up) as u8);
        x.extend(play(inst, HOP_S));
    }
    let track = track(&x, note);
    // The very first and last breath may be silent; between them the note must be there.
    let inner = &track[track.len() / 8..track.len() * 7 / 8];
    for f in inner {
        let off = f.0.is_none_or(|c| c.abs() > ON_NOTE_CENTS);
        out.swell_off.add(off, off as u8 as f32);
    }
    let jump = inner.windows(3).map(|w| (w[2].1 - w[0].1).abs()).fold(0.0, f32::max);
    out.swell_jumps.add(jump > JUMP_DB, ramp(jump, 0.3 * JUMP_DB, 2.0 * JUMP_DB));
}

fn slurs(inst: &mut dyn Instrument, note: u8, range: (u8, u8), out: &mut Stability) {
    for interval in SLURS {
        let to = note as i32 + interval;
        if to < range.0 as i32 || to > range.1 as i32 {
            continue;
        }
        let to = to as u8;
        for breath in [45, 90] {
            let (track, dip) = trace_slur(inst, note, to, breath);
            let locked = lock_ms(&track);
            out.dips.push((interval, dip));
            // A hole this deep is heard as a new attack, however soon the note is there.
            let missed = dip < ARTICULATED_DB || locked.is_none_or(|ms| ms > late_ms(to));
            out.slurs.add(missed, late_strain(locked, late_ms(to)));
            if missed {
                out.missed_slurs.push(Miss { from: note, to, breath });
            }
        }
    }
}

/// One slur frame by frame (every 10 ms, from the new note-on): cents from the new note and level;
/// and the dip between the two notes, measured as `phrase` does on recordings.
pub fn trace_slur(inst: &mut dyn Instrument, from: u8, to: u8, breath: u8) -> (Vec<(Option<f32>, f32)>, f32) {
    inst.reset();
    inst.midi(0xb0, 2, breath);
    play(inst, 0.009);
    inst.midi(0x90, from, 100);
    let mut x = play(inst, SLUR_S);
    let switch = x.len();
    inst.midi(0x90, to, 100);
    x.extend(play(inst, 0.001));
    inst.midi(0x80, from, 0);
    x.extend(play(inst, SLUR_S));
    let track = track(&x[switch..], to);
    // Two periods of the lower note, every 2.5 ms: a longer window hides a short hole.
    let window = (2.4 * SR / midi_hz(from.min(to) as f32)) as usize;
    let before = to_db(rms(&x[switch - (0.05 * SR) as usize..switch]));
    let lowest = (switch - window..switch + (DIP_S * SR) as usize)
        .step_by((0.0025 * SR) as usize)
        .map(|at| to_db(rms(&x[at..at + window])))
        .fold(f32::INFINITY, f32::min);
    let dip = lowest - 0.5 * (before + settled_db(&track));
    (track, dip)
}

/// Quick tonguing of one note: each must speak within its own short length.
fn repeats(inst: &mut dyn Instrument, note: u8, out: &mut Stability) {
    let tongue_s = TONGUE_S + (late_ms(note) - LATE_MS) / 1000.0;
    for breath in [60, 100] {
        inst.reset();
        for _ in 0..4 {
            inst.midi(0xb0, 2, breath);
            play(inst, 0.009);
            inst.midi(0x90, note, 100);
            let x = play(inst, tongue_s);
            inst.midi(0xb0, 2, 0);
            inst.midi(0x80, note, 0);
            play(inst, TONGUE_GAP_S);
            let locked = lock_ms(&track(&x, note));
            let missed = locked.is_none();
            out.repeats.add(missed, late_strain(locked, 0.5 * tongue_s * 1000.0));
            if missed {
                out.missed_repeats.push(Miss { from: note, to: note, breath });
            }
        }
    }
}

/// A note is played in many ways, and a model may find it in one and miss it in the next.
fn starts(inst: &mut dyn Instrument, note: u8, range: (u8, u8), out: &mut Stability) {
    for (i, breath) in START_BREATHS.into_iter().enumerate() {
        for (j, rise_ms) in START_RISES_MS.into_iter().enumerate() {
            // Each moment and each note before meets every breath and every rise once.
            let moment_ms = START_MOMENTS_MS[(i + j) % 3];
            let after = START_AFTER[(i + 2 * j) % 3].map(|by| i32::from(note) + by);
            let after = after.filter(|n| (i32::from(range.0)..=i32::from(range.1)).contains(n)).map(|n| n as u8);
            let speaks_ms = start(inst, note, breath, rise_ms, moment_ms, after);
            let start = Start { note, breath, rise_ms, after, speaks_ms };
            out.starts.add(start.missed(), late_strain(speaks_ms, start.limit_ms()));
            if start.missed() {
                out.missed_starts.push(start);
            }
        }
    }
}

fn start(
    inst: &mut dyn Instrument,
    note: u8,
    breath: u8,
    rise_ms: f32,
    moment_ms: f32,
    after: Option<u8>,
) -> Option<f32> {
    inst.reset();
    if let Some(before) = after {
        inst.midi(0xb0, 2, breath);
        inst.midi(0x90, before, 100);
        play(inst, TONGUE_S);
        inst.midi(0xb0, 2, 0);
        inst.midi(0x80, before, 0);
        play(inst, TONGUE_GAP_S);
    }
    // A controller sends its breath about every 6 ms.
    const TICK_MS: f32 = 6.0;
    let length_ms = 2.0 * late_ms(note) + 1.5 * rise_ms + 150.0;
    let (mut x, mut now, mut next_breath) = (Vec::new(), 0.0, 0.0);
    let mut on = false;
    while now < length_ms {
        if now >= next_breath && now <= rise_ms + TICK_MS {
            let share = if rise_ms > 0.0 { (now / rise_ms).min(1.0) } else { 1.0 };
            inst.midi(0xb0, 2, (f32::from(breath) * share).max(8.0) as u8);
            next_breath += TICK_MS;
        }
        if !on && now >= moment_ms {
            inst.midi(0x90, note, 100);
            on = true;
        }
        let heard = play(inst, 0.001);
        if on {
            x.extend(heard);
        }
        now += 1.0;
    }
    let track = track(&x, note);
    let end = &track[track.len().saturating_sub((LOCK_S / HOP_S) as usize)..];
    let stays = end.iter().all(|f| f.0.is_some_and(|c| c.abs() < ON_NOTE_CENTS));
    lock_ms(&track).filter(|_| stays)
}

/// Everything about one note of the range.
fn scan_note(inst: &mut dyn Instrument, note: u8, range: (u8, u8)) -> Stability {
    let mut out = Stability::default();
    for breath in HELD_BREATHS {
        let h = held(inst, note, breath);
        let faults = h.faults();
        let has = |what| faults.contains(&what);
        let wrong = has("silent") || has("wrong note");
        let or_wrong = |strain: f32| if wrong { 1.0 } else { strain };
        out.wrong.add(wrong, or_wrong(0.0));
        out.late.add(has("speaks late"), or_wrong(late_strain(h.speaks_ms, late_ms(note))));
        out.mistuned.add(has("out of tune"), or_wrong(ramp(h.cents.abs(), 0.2 * MISTUNED_CENTS, 2.0 * MISTUNED_CENTS)));
        let warble = ramp(h.warble_cents, 0.3 * WARBLE_CENTS, 2.0 * WARBLE_CENTS);
        let wobble = ramp(h.wobble_db, 0.3 * WOBBLE_DB, 2.0 * WOBBLE_DB);
        out.warbling.add(has("warbles"), or_wrong(warble.max(wobble)));
        out.rough.add(has("rough"), or_wrong(ramp(h.rough_db, ROUGH_DB - 10.0, ROUGH_DB + 10.0)));
        if let Some(softer) = out.held.last() {
            let drop = softer.level_db - h.level_db;
            out.fading.add(drop > FADE_DB, ramp(drop + 1.0, 0.0, 1.0 + 3.0 * FADE_DB));
            if softer.speaks_ms.is_some() && h.speaks_ms.is_some() {
                let shift = (h.cents - softer.cents).abs();
                out.shifts.add(shift > SHIFT_CENTS, ramp(shift, 0.3 * SHIFT_CENTS, 2.0 * SHIFT_CENTS));
            }
        }
        out.held.push(h);
    }
    // Towards the middle of the range, so that a pair is never outside it.
    let next = if note < range.1 { note + 1 } else { note - 1 };
    for breath in STEP_BREATHS.into_iter().filter(|_| range.0 < range.1) {
        let here = out.held.iter().find(|h| h.breath == breath).map_or(0.0, |h| h.level_db);
        let step = (steady_db(inst, next, breath) - here).abs();
        out.steps.add(step > STEP_DB, ramp(step, 0.3 * STEP_DB, 2.0 * STEP_DB));
    }
    swell(inst, note, &mut out);
    slurs(inst, note, range, &mut out);
    repeats(inst, note, &mut out);
    starts(inst, note, range, &mut out);
    out
}

/// Scans the given notes one after another on one instrument; slurs stay within `range`.
pub fn scan_notes(inst: &mut dyn Instrument, notes: &[u8], range: (u8, u8)) -> Stability {
    let mut out = Stability::default();
    notes.iter().for_each(|&n| out.merge(scan_note(inst, n, range)));
    out
}

/// Scans the notes `low..=high` in steps of `step`, each on a fresh instrument from `make`.
/// Uses all processors where threads exist.
pub fn scan_stability<I: Instrument>(make: impl Fn() -> I + Sync, low: u8, high: u8, step: u8) -> Stability {
    let notes: Vec<u8> = (low..=high).step_by(step.max(1) as usize).collect();
    let one = |note: u8| scan_note(&mut make(), note, (low, high));
    let mut out = Stability::default();
    par::map(&notes, |&note| one(note)).into_iter().for_each(|s| out.merge(s));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrument::profile::FLUTE;
    use crate::instrument::SpectralInstrument;

    /// Speaks a fifth too high, or whatever it is told.
    struct Detuned(SpectralInstrument, i32);

    impl Instrument for Detuned {
        fn midi(&mut self, status: u8, d1: u8, d2: u8) {
            let d1 = if matches!(status & 0xf0, 0x80 | 0x90) { (d1 as i32 + self.1) as u8 } else { d1 };
            Instrument::midi(&mut self.0, status, d1, d2);
        }
        fn render(&mut self, out: &mut [f32]) {
            Instrument::render(&mut self.0, out);
        }
        fn reset(&mut self) {
            Instrument::reset(&mut self.0);
        }
        fn set_breath_floor(&mut self, floor: u8) {
            Instrument::set_breath_floor(&mut self.0, floor);
        }
    }

    #[test]
    fn a_steady_instrument_passes_and_a_wrong_one_does_not() {
        let good = scan_stability(|| SpectralInstrument::new(SR, &FLUTE), 67, 79, 6);
        assert!(good.score() < 5.0, "{:?}", good.tallies());
        let bad = scan_stability(|| Detuned(SpectralInstrument::new(SR, &FLUTE), 7), 67, 79, 6);
        assert_eq!(bad.wrong.share(), 1.0);
        assert_eq!(bad.slurs.share(), 1.0);
        assert_eq!(bad.repeats.share(), 1.0);
        assert_eq!((good.starts.tried, good.starts.failed), (27, 0), "{:?}", good.missed_starts);
        assert_eq!(bad.starts.share(), 1.0);
    }
}
