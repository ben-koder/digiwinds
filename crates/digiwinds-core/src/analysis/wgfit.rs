//! What a waveguide needs no search for. Its steady sound is a source (exciter + bore loop) through
//! a fixed output path: radiation high-pass, three body resonances, breath tilt, and level. Rendered
//! once per note over a grid of drives, the source tells everything about the path, so
//! [`settle`] solves tuning, path, breath response and level of any candidate for its lips, reed or
//! bore in a fraction of a second. A search ([`voice`]) is left with what the physics decides.

use super::card::{brightness, Heard, Reference, Row, BREATHS as CARD_BREATHS};
use super::fit::{nelder_mead, score, Cost, Target};
use super::foresight::{slurs_are_known, solve_slurs, SLUR_FIELDS};
use super::note::{measure, rms, to_db, yin, Spectrum};
use super::par;
use crate::instrument::profile::Formant;
use crate::instrument::waveguide::{tilt_gain, Exciter, OutputPath, TUNED_BREATH, TUNE_LOW, TUNE_POINTS, TUNE_STEP};
use crate::instrument::{WaveguideInstrument, WgProfile};
use crate::synth::midi_hz;

const SR: f32 = 48_000.0;
/// Breaths of the grid, blown with a straight breath curve: the drive is breath / 127.
const BREATHS: [f32; 16] =
    [8.0, 16.0, 24.0, 32.0, 40.0, 48.0, 56.0, 64.0, 72.0, 80.0, 88.0, 96.0, 104.0, 112.0, 120.0, 127.0];
const SETTLE_S: f32 = 0.6;
const MEASURE_S: f32 = 0.3;

/// Rendered source spectra: one per (note, grid drive); `None` if the note did not sound.
pub struct SourceGrid {
    pub notes: Vec<u8>,
    spectra: Vec<[Option<Spectrum>; BREATHS.len()]>,
}

/// Sources are rendered this quiet, well below the limiter (some are 30 dB above it), and scaled back.
const SOURCE_GAIN: f32 = 0.01;

/// The profile with its output path neutral: no body, no radiation filter, no level span.
fn source_profile(p: &WgProfile) -> WgProfile {
    WgProfile {
        room: 0.0,
        jitter_cents: 0.0,
        jitter_pressure: 0.0,
        body: [Formant { hz: 1000.0, db: 0.0, octaves: 1.0 }; 3],
        radiation_hz: 1.0,
        dynamics_db: 0.0,
        trim: [0.0; TUNE_POINTS],
        tilt_hz_soft: 0.0,
        even_low_db: 0.0,
        even_high_db: 0.0,
        gain: SOURCE_GAIN,
        breath_curve: 1.0,
        ..*p
    }
}

fn render_one(p: &WgProfile, note: u8, breath: f32, max_hz: f32) -> Option<Spectrum> {
    let mut inst = WaveguideInstrument::new(SR, p);
    inst.perf.midi(0xb0, 2, breath.round() as u8);
    let mut warm = vec![0.0; (SR * 0.01) as usize];
    inst.render(&mut warm);
    inst.perf.midi(0x90, note, 100);
    let mut buf = vec![0.0; (SR * (SETTLE_S + MEASURE_S)) as usize];
    inst.render(&mut buf);
    steady(&buf[(SR * SETTLE_S) as usize..], note, max_hz)
}

/// Every second drive is enough while searching; full drive is among them.
fn on_coarse_grid(j: usize) -> bool {
    (BREATHS.len() - 1 - j) % 2 == 0
}

/// The note on the coarse grid in one breath, from soft to loud: a third of the work, and about the
/// same answer.
fn render_rising(p: &WgProfile, note: u8, max_hz: f32) -> [Option<Spectrum>; BREATHS.len()] {
    const SETTLE_S: f32 = 0.12;
    const MEASURE_S: f32 = 0.15;
    let mut inst = WaveguideInstrument::new(SR, p);
    let mut on = false;
    std::array::from_fn(|j| {
        if !on_coarse_grid(j) {
            return None;
        }
        inst.perf.midi(0xb0, 2, BREATHS[j] as u8);
        if !on {
            inst.render(&mut vec![0.0; (SR * 0.01) as usize]);
            inst.perf.midi(0x90, note, 100);
            on = true;
        }
        let mut buf = vec![0.0; (SR * (SETTLE_S + MEASURE_S)) as usize];
        inst.render(&mut buf);
        steady(&buf[(SR * SETTLE_S) as usize..], note, max_hz)
    })
}

/// The spectrum of a steady tone, if it is `note`.
fn steady(tail: &[f32], note: u8, max_hz: f32) -> Option<Spectrum> {
    let target_hz = midi_hz(note as f32);
    // Reject regimes that cracked or jumped partial (e.g. during loop-parameter search).
    let f0 = yin(tail, SR)?;
    if (1200.0 * (f0 / target_hz).log2()).abs() > 150.0 {
        return None;
    }
    let mut s = measure(tail, SR, target_hz, max_hz);
    s.harmonics.iter_mut().for_each(|a| *a /= SOURCE_GAIN);
    // Reject period-doubled / multiphonic regimes (subharmonics show up between k·f0 as > −15 dB noise).
    (s.harmonic_power() > 1e-8 && s.noise_to_tone_db() < -15.0).then_some(s)
}

/// Does the note sound without the player's buzz and the pilot? They may help it to start, not play it.
pub fn sounds_alone(p: &WgProfile, note: u8) -> bool {
    let drive = (TUNED_BREATH as f32 / 127.0).powf(p.breath_curve);
    let alone = WgProfile { seed: 0.0, buzz: 0.0, ..source_profile(p) };
    render_one(&alone, note, 127.0 * drive, 2000.0).is_some()
}

/// Soft, medium and the breath of the tuning.
pub const HELPED_BREATHS: [u8; 3] = [20, 45, TUNED_BREATH];

/// At how many of [`HELPED_BREATHS`] a reed's note dies away or leaves its pitch once the pilot and the
/// guard are taken away. They may choose the note among those the tube has, not play it.
pub fn dies_alone(p: &WgProfile, note: u8) -> usize {
    let quiet = WgProfile { jitter_cents: 0.0, jitter_pressure: 0.0, room: 0.0, ..*p };
    let dies = |breath: &&u8| {
        let mut inst = WaveguideInstrument::new(SR, &quiet);
        inst.perf.midi(0xb0, 2, **breath);
        inst.perf.midi(0x90, note, 100);
        let mut x = vec![0.0; (0.3 * SR) as usize];
        inst.render(&mut x);
        inst.stop_helping();
        let mut rest = vec![0.0; (0.5 * SR) as usize];
        inst.render(&mut rest);
        let tail = &rest[(0.3 * SR) as usize..];
        let kept = to_db(rms(tail)) - to_db(rms(&x[(0.2 * SR) as usize..]));
        let off = yin(tail, SR).map_or(f32::MAX, |f| (1200.0 * (f / midi_hz(f32::from(note))).log2()).abs());
        kept < -12.0 || off > MAX_TUNING_CENTS
    };
    HELPED_BREATHS.iter().filter(dies).count()
}

/// Further off than this, a note is on another partial and says nothing about tuning.
const MAX_TUNING_CENTS: f32 = 150.0;

/// Pitch error (cents) at each point of the tuning grid within the range, and the table that
/// cancels it. The exciter is nonlinear: repeat until the errors are small.
pub fn calibrate(p: &WgProfile) -> ([Option<f32>; TUNE_POINTS], [f32; TUNE_POINTS]) {
    let steady = WgProfile { jitter_cents: 0.0, jitter_pressure: 0.0, breath_pitch_cents: 0.0, room: 0.0, ..*p };
    let measured: [Option<f32>; TUNE_POINTS] = std::array::from_fn(|i| {
        let note = TUNE_LOW + i as f32 * TUNE_STEP;
        if note < p.low_note as f32 - TUNE_STEP || note > p.high_note as f32 + TUNE_STEP {
            return None;
        }
        let mut inst = WaveguideInstrument::new(SR, &steady);
        inst.perf.midi(0xb0, 2, TUNED_BREATH);
        let mut buf = vec![0.0; (SR * 0.02) as usize];
        inst.render(&mut buf);
        inst.perf.midi(0x90, note as u8, 100);
        let mut buf = vec![0.0; (SR * 0.8) as usize];
        inst.render(&mut buf);
        let tail = &buf[(SR * 0.5) as usize..];
        let hz = yin(tail, SR).filter(|_| to_db(rms(tail)) > -45.0)?;
        Some(1200.0 * (hz / midi_hz(note)).log2()).filter(|c| c.abs() < MAX_TUNING_CENTS)
    });
    let nearest = |i: usize| (0..TUNE_POINTS).filter(|&k| measured[k].is_some()).min_by_key(|&k| k.abs_diff(i));
    let table = std::array::from_fn(|i| {
        let j = nearest(i).unwrap_or(i);
        // Within the range a point keeps its own value if it could not be measured.
        p.tune[j] - measured[j].unwrap_or(0.0)
    });
    (measured, table)
}

/// Renders the source of `notes`.
fn render_sources(p: &WgProfile, notes: &[u8], max_hz: f32, care: Care) -> SourceGrid {
    let src = source_profile(p);
    let spectra = match care {
        Care::Quick => notes.iter().map(|&n| render_rising(&src, n, max_hz)).collect(),
        Care::Fair => {
            let one = |n, j| on_coarse_grid(j).then(|| render_one(&src, n, BREATHS[j], max_hz)).flatten();
            notes.iter().map(|&n| std::array::from_fn(|j| one(n, j))).collect()
        }
        Care::Full => par::map(notes, |&n| BREATHS.map(|b| render_one(&src, n, b, max_hz))),
    };
    SourceGrid { notes: notes.to_vec(), spectra }
}

/// Weight of the level error between low and high notes, in the cost of a waveguide fit.
const BALANCE_WEIGHT: f32 = 0.5;

/// Even harmonics are raised no further than this.
const MAX_EVEN_DB: f32 = 6.0;
/// The 2nd harmonic alone may be raised by more: flutes need 10 to 13 dB.
const MAX_SECOND_DB: f32 = 15.0;
/// Share of the odd harmonics in the power of a tone; with less it reads as an octave higher.
const MIN_ODD: f32 = 0.25;
/// What a dB² of `even_low_db` or `even_high_db` costs: they are not to do what the body can.
const EVEN_WEIGHT: f32 = 0.02;

/// Steady cost of `p` (its output path) on a grid rendered from the same source parameters.
/// Recordings at one gain also say how loud low notes are against high ones; that counts too.
fn path_cost(p: &WgProfile, grid: &SourceGrid, targets: &[Target], max_hz: f32) -> Cost {
    let breaths = BREATHS.map(|b| 127.0 * (b / 127.0).powf(1.0 / p.breath_curve));
    let level = BREATHS.map(|b| 10f32.powf(p.dynamics_db * (b / 127.0 - 1.0) / 20.0));
    let tilt = BREATHS.map(|b| tilt_gain(p, b / 127.0, p.loop_rate(SR)));
    let output = OutputPath::new(p, p.loop_rate(SR));
    let mut heard: Vec<Option<[Vec<f32>; BREATHS.len()]>> = grid.notes.iter().map(|_| None).collect();
    let (mut c, _) = score(targets, max_hz, breaths.iter().copied(), |t, breath, amps| {
        let Some(row) = grid.notes.iter().position(|&n| n == t.note) else { return false };
        let Some(j) = breaths.iter().position(|&b| b == breath) else { return false };
        if grid.spectra[row][j].is_none() {
            return false;
        }
        let all = heard[row].get_or_insert_with(|| {
            let count = grid.spectra[row].iter().flatten().map(|s| s.harmonics.len()).max().unwrap_or(0);
            let f0 = midi_hz(t.note as f32);
            let fixed: Vec<f32> =
                (1..=count).map(|k| output.gain(k as f32 * f0) * p.harmonic_gain(f32::from(t.note), k)).collect();
            std::array::from_fn(|j| {
                let harmonics = grid.spectra[row][j].iter().flat_map(|s| &s.harmonics).zip(&fixed).enumerate();
                harmonics.map(|(k, (a, g))| a * g * level[j] * tilt[j]((k + 1) as f32 * f0)).collect()
            })
        });
        amps.clone_from(&all[j]);
        true
    });
    c.total += BALANCE_WEIGHT * c.balance_db * c.balance_db;
    c.total += EVEN_WEIGHT * (p.even_low_db.powi(2) + p.even_high_db.powi(2));
    // At every breath, not only those of the recordings.
    let lacking = heard.iter().flatten().flatten().filter(|a| !a.is_empty()).map(|a| {
        let odd: f32 = a.iter().step_by(2).map(|a| a * a).sum();
        let all: f32 = a.iter().map(|a| a * a).sum();
        (10.0 * (MIN_ODD * all / odd.max(1e-20)).max(1.0).log10()).powi(2)
    });
    c.total += lacking.sum::<f32>() / (heard.len() * BREATHS.len()) as f32;
    c
}

struct Param {
    lo: f32,
    hi: f32,
    log: bool,
    get: fn(&WgProfile) -> f32,
    set: fn(&mut WgProfile, f32),
}

macro_rules! param {
    ($lo:expr, $hi:expr, $log:expr, $($field:tt)+) => {
        Param { lo: $lo, hi: $hi, log: $log, get: |p| p.$($field)+, set: |p, v| p.$($field)+ = v }
    };
}

/// What the path does to harmonic `k` of `note` for being even.
fn params(p: &WgProfile) -> Vec<Param> {
    let mut v = vec![
        param!(20.0, 3000.0, true, radiation_hz),
        param!(0.0, 24.0, false, dynamics_db),
        param!(100.0, 6000.0, true, body[0].hz),
        param!(-12.0, 15.0, false, body[0].db),
        param!(0.15, 1.5, false, body[0].octaves),
        param!(100.0, 6000.0, true, body[1].hz),
        param!(-12.0, 15.0, false, body[1].db),
        param!(0.15, 1.5, false, body[1].octaves),
        param!(100.0, 6000.0, true, body[2].hz),
        param!(-12.0, 15.0, false, body[2].db),
        param!(0.15, 1.5, false, body[2].octaves),
    ];
    // Woodwinds: the registers differ in this. Brass and strings have one register.
    if p.register_break > 0 {
        // The low notes of no recorded reed have more of them than the model.
        let (low, high) = match p.exciter {
            _ if p.even_second => (MAX_SECOND_DB, MAX_SECOND_DB),
            Exciter::Jet => (MAX_EVEN_DB, MAX_EVEN_DB),
            _ => (0.0, MAX_EVEN_DB),
        };
        v.push(param!(-20.0, low, false, even_low_db));
        v.push(param!(-20.0, high, false, even_high_db));
    }
    if p.tilt_hz_soft > 0.0 {
        v.push(param!(200.0, 20000.0, true, tilt_hz_soft));
        v.push(param!(200.0, 20000.0, true, tilt_hz_full));
    }
    v
}

fn to_unit(p: &Param, x: f32) -> f32 {
    let (lo, hi, x) = if p.log { (p.lo.ln(), p.hi.ln(), x.max(p.lo).ln()) } else { (p.lo, p.hi, x) };
    ((x - lo) / (hi - lo)).clamp(0.0, 1.0)
}

fn from_unit(p: &Param, u: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    if p.log {
        (p.lo.ln() + u * (p.hi.ln() - p.lo.ln())).exp()
    } else {
        p.lo + u * (p.hi - p.lo)
    }
}

/// A field a search may move: its name, the range that makes sense, and whether it is searched in
/// proportion.
pub type Field = (&'static str, f32, f32, bool);

const LIPS: &[Field] = &[
    ("pressure_soft", 1.5, 8.0, true),
    ("pressure_full", 4.0, 20.0, true),
    ("zeta", 0.08, 1.2, true),
    ("zeta_soft", 0.3, 1.0, false),
    ("reed_q", 0.1, 0.9, true),
    ("lip_ratio", 0.7, 1.0, false),
    ("rest_opening", 0.0, 0.3, false),
    ("steepen", 0.5, 20.0, true),
    ("cup_z", 0.8, 6.0, true),
    ("cup_r", 0.2, 2.5, true),
    ("loss", 0.6, 0.98, false),
    ("loss_hz", 700.0, 9000.0, true),
    ("apex_ratio", 0.08, 0.45, false),
    ("buzz", 0.1, 3.0, true),
];
const REED: &[Field] = &[
    ("pressure_soft", 0.25, 0.75, false),
    ("pressure_full", 0.48, 1.0, false),
    ("zeta", 0.15, 1.15, true),
    ("zeta_soft", 0.2, 1.0, false),
    ("reed_hz", 1500.0, 12_000.0, true),
    ("reed_q", 0.2, 2.5, true),
    ("reed_hz_soft", 1800.0, 8000.0, true),
    ("reed_q_soft", 0.3, 3.0, true),
    ("loss", 0.9, 0.99, false),
    ("loss_hz", 900.0, 8000.0, true),
];
/// The missing tip of a cone, and the help its fundamental needs to win.
const CONE: &[Field] = &[
    ("apex_hz", 300.0, 2000.0, true),
    ("apex_damp_hz", 300.0, 3000.0, true),
    // At half a period the reed opens and closes symmetrically, which leaves no even harmonics.
    ("apex_max", 0.25, 0.5, false),
    ("apex_ratio", 0.05, 0.3, false),
    ("seed", 0.05, 0.8, true),
    ("speak", 0.0, 0.3, false),
];
const JET: &[Field] = &[
    ("pressure_soft", 0.15, 0.6, false),
    ("pressure_full", 0.6, 1.5, false),
    ("jet_ratio", 0.3, 0.7, false),
    ("jet_offset", 0.3, 1.4, false),
    ("jet_gain", 0.05, 0.35, true),
    ("turbulence", 0.01, 0.4, true),
    ("air", 0.05, 4.0, true),
    ("loss", 0.92, 0.99, false),
    ("loss_hz", 3000.0, 12_000.0, true),
];
const BOW: &[Field] = &[
    ("pressure_soft", 0.05, 0.3, false),
    ("pressure_full", 0.2, 0.8, false),
    ("zeta", 0.2, 0.95, false),
    ("zeta_soft", 0.2, 1.0, false),
    ("bow_position", 0.08, 0.22, false),
    ("loss", 0.96, 0.999, false),
    ("loss_hz", 800.0, 12_000.0, true),
];
const ARTICULATION: &[Field] = &[
    ("accent", -0.7, 0.3, false),
    ("accent_ms", 10.0, 100.0, true),
    ("voicing_ms", 0.0, 60.0, false),
    ("tongue_ms", 4.0, 30.0, true),
    ("slur_ms", 8.0, 40.0, true),
    ("leap_ms", 8.0, 60.0, true),
    ("key_loss", 0.0, 0.98, false),
    ("leap_loss", 0.0, 0.98, false),
    ("octave_loss", 0.0, 0.98, false),
];
/// The mouthpiece is known: its resonance is searched only this far around the given one.
const CUP_RANGE: f32 = 1.3;

/// The fields that decide how the instrument speaks, holds and sounds at its source. [`settle`]
/// takes care of the others.
pub fn voice(p: &WgProfile) -> Vec<Field> {
    let mut fields = match p.exciter {
        Exciter::Lips => LIPS.to_vec(),
        Exciter::Reed | Exciter::DoubleReed => REED.to_vec(),
        Exciter::Jet => JET.to_vec(),
        Exciter::Bowed => BOW.to_vec(),
    };
    // What the profile does without stays off.
    fields.retain(|(name, ..)| !name.ends_with("_soft") || p.field(name).is_some_and(|v| v > 0.0));
    if p.exciter == Exciter::Lips && p.cup_hz > 0.0 {
        fields.push(("cup_hz", p.cup_hz / CUP_RANGE, p.cup_hz * CUP_RANGE, true));
    }
    if matches!(p.exciter, Exciter::Reed | Exciter::DoubleReed) && p.apex_hz > 0.0 {
        fields.extend(CONE);
    }
    if p.vented() {
        fields.push(("vent", 0.12, 0.45, true));
    }
    fields.extend(ARTICULATION);
    fields
}

/// The recorded dips of slurs, where the losses that make them can be worked out.
fn known_slurs(p: &WgProfile, reference: &Reference) -> Option<[f32; 3]> {
    reference.slur_dips.filter(|_| slurs_are_known(p))
}

/// Is this parameter worked out by [`settle`], so that searching or setting it would be undone?
pub fn is_settled(field: &str, p: &WgProfile, reference: &Reference) -> bool {
    const FIELDS: [&str; 6] = ["breath_curve", "dynamics_db", "tilt_hz_soft", "tilt_hz_full", "radiation_hz", "gain"];
    if SLUR_FIELDS.contains(&field) {
        return known_slurs(p, reference).is_some();
    }
    FIELDS.contains(&field) || ["tune_", "trim_", "body", "even_"].iter().any(|table| field.starts_with(table))
}

/// How thoroughly to [`settle`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Care {
    /// For a candidate among many, on this thread: once, on a coarse grid blown in one breath, from a
    /// path that is about right.
    Quick,
    /// For a candidate that may be the last one: the same with every breath blown afresh.
    Fair,
    /// For a result, on all processors.
    Full,
}

/// Gives `p` the tuning, output path, breath response, level and, where they are known, the losses of
/// slurs that it needs, judged on `notes`. With no
/// recordings the path stays; without a sound to be like, the breath response does.
pub fn settle(p: &WgProfile, reference: &Reference, notes: &[u8], max_hz: f32, care: Care) -> WgProfile {
    let (evaluations, rounds) = if care == Care::Full { (4000, 3) } else { (250, 1) };
    let mut p = *p;
    for _ in 0..rounds {
        p.tune = calibrate(&p).1;
    }
    // Only the breath curve matters to the tuning, and hardly.
    let grid = render_sources(&p, notes, max_hz, care);
    let targets: Vec<Target> = reference.targets.iter().filter(|t| notes.contains(&t.note)).cloned().collect();
    if !targets.is_empty() {
        p = fit_path(&p, &grid, &targets, max_hz, evaluations);
    }
    // What the recordings say about soft and loud, if they have both.
    let dynamics = |note: u8| targets.iter().filter(|t| t.note == note && t.spectrum.level_db.is_finite()).count();
    let span = targets.iter().any(|t| dynamics(t.note) > 1).then_some(p.dynamics_db);
    let like: Vec<(usize, &Row)> =
        (reference.like.iter()).filter_map(|(note, row)| Some((notes.iter().position(|n| n == note)?, row))).collect();
    let p = if like.is_empty() { with_level(&p, &grid) } else { fit_breath(&p, &grid, &like, span) };
    // Last: how fast a note comes back after a key change depends on the breath curve.
    known_slurs(&p, reference).map_or(p, |dips| solve_slurs(&p, dips, notes))
}

/// Mean level of the range at full breath, dBFS.
const FULL_LEVEL_DB: f32 = -16.0;
/// Level in dB and brightness (see [`Heard::brightness`]).
type Tone = (f32, f32);
/// Blown this much less than where it still sounds, a note is silent, and that is this far off.
const LOST_DRIVE: f32 = 0.1;
const LOST_DB: f32 = 40.0;

/// The sound of each note of the grid by drive, through the output path of `p` with neither level
/// span nor trim.
fn tones(p: &WgProfile, grid: &SourceGrid) -> Vec<Vec<(f32, Tone)>> {
    let output = OutputPath::new(p, p.loop_rate(SR));
    let tone = |note: u8, s: &Spectrum, drive: f32| {
        let tilt = tilt_gain(p, drive, p.loop_rate(SR));
        let gain = |k: usize| {
            output.gain((k + 1) as f32 * s.f0) * tilt((k + 1) as f32 * s.f0) * p.harmonic_gain(f32::from(note), k + 1)
        };
        let heard: Vec<f32> = s.harmonics.iter().enumerate().map(|(k, a)| a * gain(k)).collect();
        let power: f32 = heard.iter().map(|a| 0.5 * a * a).sum();
        (10.0 * power.max(1e-20).log10(), brightness(&heard, s.f0))
    };
    let row = |(&note, row): (&u8, &[Option<Spectrum>; BREATHS.len()])| {
        let heard = row.iter().zip(BREATHS).filter_map(|(s, b)| Some((b / 127.0, tone(note, s.as_ref()?, b / 127.0))));
        heard.collect()
    };
    grid.notes.iter().zip(&grid.spectra).map(row).collect()
}

/// The tone at `drive`, between the measured ones.
fn at(curve: &[(f32, Tone)], drive: f32) -> Option<Tone> {
    let (first, last) = (curve.first()?, curve.last()?);
    if drive <= first.0 {
        return Some(first.1);
    }
    let Some(i) = curve.iter().position(|(d, _)| *d >= drive) else { return Some(last.1) };
    let ((d0, a), (d1, b)) = (curve[i - 1], curve[i]);
    let t = (drive - d0) / (d1 - d0);
    Some((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t))
}

/// `p` with its gain set so that full breath is as loud as on the other instruments.
fn with_level(p: &WgProfile, grid: &SourceGrid) -> WgProfile {
    let levels: Vec<f32> = tones(p, grid).iter().filter_map(|row| Some(at(row, 1.0)?.0)).collect();
    if levels.is_empty() {
        return *p;
    }
    let mean = levels.iter().sum::<f32>() / levels.len() as f32;
    WgProfile { gain: 10f32.powf((FULL_LEVEL_DB - mean) / 20.0), ..*p }
}

/// The level table follows the notes it was measured on over about this many semitones.
const TRIM_REACH: f32 = 5.0;

/// What a dB² between this level span and the recorded one costs beside a dB² at each breath. The
/// card is as strict: it allows 2 dB between soft and loud, and 4 dB at each breath.
const SPAN_WEIGHT: f32 = 0.36;
/// A note at full breath may peak up to here; the limiter is close above.
const PEAK: f32 = 0.8;

/// The gain in dB, with neither span nor trim, at which `note` just stays below the limiter.
fn headroom_db(p: &WgProfile, note: u8) -> f32 {
    let quiet = WgProfile { room: 0.0, trim: [0.0; TUNE_POINTS], gain: SOURCE_GAIN, ..*p };
    let mut inst = WaveguideInstrument::new(SR, &quiet);
    inst.perf.midi(0xb0, 2, 127);
    inst.render(&mut vec![0.0; (SR * 0.01) as usize]);
    inst.perf.midi(0x90, note, 100);
    let mut x = vec![0.0; (SR * 0.4) as usize];
    inst.render(&mut x);
    let peak = x.iter().fold(1e-9f32, |m, v| m.max(v.abs()));
    to_db(PEAK / (peak / SOURCE_GAIN))
}

/// The breath curve, level span, gain and `trim` table with which `p` is as loud and bright at each
/// breath as the sound in `like`. They decide which breath gives which tone; the tones stay.
/// `recorded_span`: the level span that the recordings ask for.
fn fit_breath(p: &WgProfile, grid: &SourceGrid, like: &[(usize, &Row)], recorded_span: Option<f32>) -> WgProfile {
    let tones = tones(p, grid);
    let wanted: Vec<(&[(f32, Tone)], u8, Vec<(f32, Tone)>)> = like
        .iter()
        .filter(|(n, _)| !tones[*n].is_empty())
        .map(|(n, row)| {
            let heard = |(b, h): (&u8, &Option<Heard>)| {
                h.as_ref().map(|h| (f32::from(*b) / 127.0, (h.level_db(), h.brightness())))
            };
            (&tones[*n][..], grid.notes[*n], CARD_BREATHS.iter().zip(row.iter()).filter_map(heard).collect())
        })
        .filter(|(_, _, wanted): &(_, _, Vec<_>)| !wanted.is_empty())
        .collect();
    if wanted.is_empty() {
        return with_level(p, grid);
    }
    // Every note may be moved up or down as a whole; the rest is the error. A semitone of brightness
    // weighs as much as a decibel.
    let points = wanted.iter().map(|w| w.2.len()).sum::<usize>() as f32;
    let judge = |curve: f32, span: f32, gains: Option<&mut Vec<f32>>| {
        let unlike = recorded_span.map_or(0.0, |recorded| SPAN_WEIGHT * (span - recorded).powi(2));
        let (mut error, mut found) = (points * unlike, Vec::new());
        for (tones, _, wanted) in &wanted {
            let (mut sum, mut squares, mut bright, mut silent) = (0.0, 0.0, 0.0, 0.0);
            for (breath, to) in wanted {
                let drive = breath.powf(curve);
                let now = at(tones, drive).expect("a note that sounds");
                let off = to.0 - (now.0 - span * (1.0 - drive));
                sum += off;
                squares += off * off;
                bright += (12.0 * (to.1 - now.1)).powi(2);
                let lost = ((tones[0].0 - drive) / LOST_DRIVE).clamp(0.0, 1.0);
                silent += (LOST_DB * lost).powi(2);
            }
            let mean = sum / wanted.len() as f32;
            error += squares - mean * sum + bright + silent;
            found.push(mean);
        }
        if let Some(gains) = gains {
            *gains = found;
        }
        error
    };
    let mut best = (f32::INFINITY, p.breath_curve, p.dynamics_db);
    // Coarse over everything sensible, then around the best.
    let (mut curves, mut spans) = ((0.3, 2.7), (0.0, 40.0));
    for _ in 0..3 {
        for i in 0..=12 {
            for j in 0..=12 {
                let curve = curves.0 + (curves.1 - curves.0) * i as f32 / 12.0;
                let span = spans.0 + (spans.1 - spans.0) * j as f32 / 12.0;
                let error = judge(curve, span, None);
                if error < best.0 {
                    best = (error, curve, span);
                }
            }
        }
        let around = |mid: f32, range: (f32, f32), least: f32| {
            let reach = (range.1 - range.0) / 8.0;
            ((mid - reach).max(least), mid + reach)
        };
        (curves, spans) = (around(best.1, curves, 0.3), around(best.2, spans, 0.0));
    }
    let mut gains = Vec::new();
    judge(best.1, best.2, Some(&mut gains));
    let blown = WgProfile { breath_curve: best.1, dynamics_db: best.2, ..*p };
    for ((_, note, _), gain) in wanted.iter().zip(&mut gains) {
        *gain = gain.min(headroom_db(&blown, *note));
    }
    let mean = gains.iter().sum::<f32>() / gains.len() as f32;
    // Smoothed over the notes; outside the range the nearest one stands.
    let trim = std::array::from_fn(|i| {
        let point = TUNE_LOW + i as f32 * TUNE_STEP;
        let point = point.clamp(f32::from(p.low_note), f32::from(p.high_note));
        let far = |note: u8| ((f32::from(note) - point) / TRIM_REACH).powi(2);
        let nearest = wanted.iter().map(|(_, n, _)| far(*n)).fold(f32::INFINITY, f32::min);
        let weighed = wanted.iter().zip(&gains).map(|((_, n, _), g)| ((nearest - far(*n)).exp(), g - mean));
        let (sum, weight) = weighed.fold((0.0, 0.0), |(s, w), (weight, g)| (s + weight * g, w + weight));
        sum / weight
    });
    WgProfile { trim, gain: 10f32.powf(mean / 20.0), ..blown }
}

/// Fits the output path: radiation, body resonances, level span, and the breath tilt if `start` has
/// one. A body resonance of 0 dB starts flat; it is spread across the spectrum first so the simplex
/// can move it.
fn fit_path(start: &WgProfile, grid: &SourceGrid, targets: &[Target], max_hz: f32, evaluations: usize) -> WgProfile {
    let mut seeded = *start;
    for (i, f) in seeded.body.iter_mut().enumerate() {
        if f.db == 0.0 {
            *f = Formant { hz: [400.0, 1200.0, 3000.0][i], db: 1.0, octaves: 0.8 };
        }
    }
    let ps = params(start);
    let apply = |u: &[f32]| {
        let mut p = seeded;
        for (param, &x) in ps.iter().zip(u) {
            (param.set)(&mut p, from_unit(param, x));
        }
        p
    };
    let f = |u: &[f32]| path_cost(&apply(u), grid, targets, max_hz).total;
    let mut x: Vec<f32> = ps.iter().map(|p| to_unit(p, (p.get)(&seeded))).collect();
    let mut used = 0;
    for step in [0.2, 0.08, 0.03] {
        let (best, n) = nelder_mead(&f, &x, step, (evaluations - used) / 2);
        x = best;
        used += n;
    }
    apply(&x)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrument::waveguide::{WG_ALTO_SAX, WG_CLARINET, WG_TRUMPET};
    use crate::render::Model;

    /// Recordings made by the model itself with a known body resonance: the fit must find it
    /// again from a flat start.
    #[test]
    fn recovers_a_body_resonance() {
        let truth = WgProfile {
            body: [
                Formant { hz: 900.0, db: 9.0, octaves: 0.5 },
                Formant { hz: 1000.0, db: 0.0, octaves: 1.0 },
                Formant { hz: 1000.0, db: 0.0, octaves: 1.0 },
            ],
            jitter_cents: 0.0,
            jitter_pressure: 0.0,
            room: 0.0,
            ..WG_CLARINET
        };
        let mut targets = Vec::new();
        for (note, dynamic, breath) in [(55u8, "pp", 40u8), (62, "mf", 85), (69, "ff", 120), (62, "ff", 120)] {
            let mut inst = WaveguideInstrument::new(SR, &truth);
            inst.perf.midi(0xb0, 2, breath);
            let mut buf = vec![0.0; (SR * 0.01) as usize];
            inst.render(&mut buf);
            inst.perf.midi(0x90, note, 100);
            let mut buf = vec![0.0; (SR * 0.9) as usize];
            inst.render(&mut buf);
            let spectrum = measure(&buf[(SR * 0.6) as usize..], SR, midi_hz(note as f32), 6000.0);
            targets.push(Target { note, dynamic, spectrum });
        }
        let start = WgProfile { body: [Formant { hz: 1000.0, db: 0.0, octaves: 1.0 }; 3], ..truth };
        let mut reference = Reference::default();
        reference.targets = targets;
        let fitted = settle(&start, &reference, &[55, 62, 69], 6000.0, Care::Full);
        let grid = render_sources(&start, &[55, 62, 69], 6000.0, Care::Full);
        let [before, after] = [start, fitted].map(|p| path_cost(&p, &grid, &reference.targets, 6000.0).shape_db);
        assert!(after < before * 0.5 && after < 1.5, "{before} -> {after}");
    }
    /// Mistuned, with another breath response and far too loud, but the same lips and bore: settling
    /// alone brings it back.
    #[test]
    fn settling_restores_tuning_and_breath_response() {
        let sound = WG_TRUMPET;
        let like = Model::Waveguide(Box::new(sound));
        let range = (sound.low_note, sound.high_note);
        let reference = Reference::new(&[], Some(("trumpet", &like)), range);
        let changed = WgProfile {
            tune: sound.tune.map(|t| t + 60.0),
            trim: [0.0; TUNE_POINTS],
            breath_curve: 0.8,
            dynamics_db: 0.0,
            gain: 2.0,
            ..sound
        };
        let notes: Vec<u8> = (range.0..=range.1).step_by(4).collect();
        let settled = settle(&changed, &reference, &notes, 8000.0, Care::Full);
        assert!((settled.breath_curve - sound.breath_curve).abs() < 0.2, "{}", settled.breath_curve);
        assert!((settled.dynamics_db - sound.dynamics_db).abs() < 2.0, "{}", settled.dynamics_db);
        let level = |p: &WgProfile| 20.0 * p.gain.log10() + p.trim[6];
        assert!((level(&settled) - level(&sound)).abs() < 2.0, "{} {}", level(&settled), level(&sound));
        for (i, (a, b)) in settled.tune.iter().zip(&sound.tune).enumerate().skip(5).take(5) {
            assert!((a - b).abs() < 8.0, "point {i}: {a} cents, was {b}");
        }
    }

    #[test]
    fn a_reed_that_leans_on_its_helper_is_found_out() {
        assert!(dies_alone(&WG_ALTO_SAX, 76) > 0);
        assert_eq!(dies_alone(&WgProfile { speak: 0.05, ..WG_ALTO_SAX }, 76), 0);
    }
}
