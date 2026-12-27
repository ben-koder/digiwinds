//! Fit a spectral-instrument profile to analysed recordings.
//!
//! Harmonics: a search over the spectral envelope and dynamics parameters. Each recorded
//! note is matched at its best breath using the analytic [`SteadyModel`], so one evaluation
//! takes about a millisecond. The cost is
//!
//!   mean shape distance² + level-consistency error² + a weak prior that pp/mf/ff land
//!   near breath 40/85/120,
//!
//! so timbre and loudness have to agree across dynamics. The prior ties the recordings'
//! dynamics to the EWI breath range.
//!
//! Noise: amplitude is multiplicative in level, pitch^exp and breath^exp, so the log
//! residual between recording and render is linear in those terms (closed-form least squares).

use super::compare::Match;
use super::note::Spectrum;
use super::search::minimize;
use crate::instrument::spectral::SteadyModel;
use crate::instrument::Profile;
use crate::synth::midi_hz;

const SR: f32 = 48_000.0;
const FLOOR_DB: f32 = -50.0;
const BREATHS: std::ops::RangeInclusive<u32> = 2..=32;
const BREATH_STEP: f32 = 4.0;
const LEVEL_WEIGHT: f32 = 0.5;
/// dB² of cost per standard deviation (25 breath units) away from the dynamic's anchor.
const ANCHOR_WEIGHT: f32 = 4.0;
const ANCHOR_SD: f32 = 25.0;

#[derive(Debug, Clone)]
pub struct Target {
    pub note: u8,
    /// `pp`, `mf`, ... as in the file name.
    pub dynamic: &'static str,
    /// `level_db` is NaN when the recording's gain is unknown; only the shape is fitted then.
    pub spectrum: Spectrum,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cost {
    pub total: f32,
    /// RMS shape distance, dB.
    pub shape_db: f32,
    /// RMS level-consistency error, dB.
    pub level_db: f32,
    /// RMS error of the level between notes (low against high), dB. Reported, not in `total`.
    pub balance_db: f32,
    /// Mean matched breath per dynamic in the order pp, mf, ff (NaN if absent).
    pub breath: [f32; 3],
    /// RMS distance of the matched breaths from the usual one of their dynamic.
    pub unusual_breath: f32,
}

fn anchor(dynamic: &str) -> Option<(usize, f32)> {
    match dynamic {
        "ppp" | "pp" | "p" => Some((0, 40.0)),
        "mp" | "mf" => Some((1, 85.0)),
        "f" | "ff" | "fff" => Some((2, 120.0)),
        _ => None,
    }
}

pub fn cost(p: &Profile, targets: &[Target], max_hz: f32) -> Cost {
    let mut models: Vec<(u8, SteadyModel)> = Vec::new();
    let breaths = BREATHS.map(|i| (i as f32 * BREATH_STEP).min(127.0));
    let (cost, _) = score(targets, max_hz, breaths, |t, breath, amps| {
        if !models.iter().any(|(n, _)| *n == t.note) {
            models.push((t.note, SteadyModel::new(p, t.note, SR)));
        }
        let model = &models.iter().find(|(n, _)| *n == t.note).expect("just inserted").1;
        model.amplitudes(p, breath, amps);
        true
    });
    cost
}

/// The breath at which a model comes closest to a target.
#[derive(Debug, Clone, Copy)]
pub struct TargetMatch {
    pub distance_db: f32,
    pub breath: f32,
    pub level_db: f32,
}

/// The steady-fit cost for any model: `amplitudes(target, breath, out)` fills the model's
/// harmonic amplitudes for that target's note at `breath` (false: unavailable). Each target is
/// matched at its best breath; shape, level consistency between dynamics, and the breath prior
/// are combined as described at the top of this module.
pub fn score(
    targets: &[Target],
    max_hz: f32,
    breaths: impl Iterator<Item = f32> + Clone,
    mut amplitudes: impl FnMut(&Target, f32, &mut Vec<f32>) -> bool,
) -> (Cost, Vec<TargetMatch>) {
    let mut amps = Vec::new();
    let (mut shape, mut prior) = (0.0, 0.0);
    let mut matched = Vec::with_capacity(targets.len());
    for t in targets {
        let mut best = (f32::INFINITY, 0.0, 0.0);
        for breath in breaths.clone() {
            if !amplitudes(t, breath, &mut amps) {
                continue;
            }
            let d = distance(&t.spectrum, &amps, max_hz);
            if d < best.0 {
                best = (d, breath, power_db(&amps));
            }
        }
        if !best.0.is_finite() {
            best.0 = -FLOOR_DB;
        }
        shape += best.0 * best.0;
        if let Some((_, b)) = anchor(t.dynamic) {
            prior += ((best.1 - b) / ANCHOR_SD).powi(2);
        }
        matched.push(best);
    }
    let n = targets.len().max(1) as f32;

    // Level differences between dynamics of the same note must match the recording's.
    let (mut level, mut level_n) = (0.0, 0);
    for (i, t) in targets.iter().enumerate() {
        let same: Vec<usize> = (0..targets.len())
            .filter(|&j| targets[j].note == t.note && targets[j].spectrum.level_db.is_finite())
            .collect();
        if same.len() < 2 || !t.spectrum.level_db.is_finite() {
            continue;
        }
        let rec_mean = same.iter().map(|&j| targets[j].spectrum.level_db).sum::<f32>() / same.len() as f32;
        let mod_mean = same.iter().map(|&j| matched[j].2).sum::<f32>() / same.len() as f32;
        let e = (t.spectrum.level_db - rec_mean) - (matched[i].2 - mod_mean);
        level += e * e;
        level_n += 1;
    }
    let level_ms = if level_n > 0 { level / level_n as f32 } else { 0.0 };

    // And between notes, averaged over their dynamics. Notes of unknown level (NaN) do not count.
    let errors: Vec<(u8, f32)> = targets
        .iter()
        .zip(&matched)
        .map(|(t, m)| (t.note, m.2 - t.spectrum.level_db))
        .filter(|(_, e)| e.is_finite())
        .collect();
    let mean_of = |note: Option<u8>| {
        let same = || errors.iter().filter(move |(n, _)| note.is_none_or(|note| note == *n)).map(|(_, e)| *e);
        same().sum::<f32>() / same().count().max(1) as f32
    };
    let mean = mean_of(None);
    let known = errors.len().max(1) as f32;
    let balance_ms = errors.iter().map(|(note, _)| (mean_of(Some(*note)) - mean).powi(2)).sum::<f32>() / known;

    let mut breath = [0.0f32; 3];
    let mut counts = [0u32; 3];
    for (t, m) in targets.iter().zip(&matched) {
        if let Some((slot, _)) = anchor(t.dynamic) {
            breath[slot] += m.1;
            counts[slot] += 1;
        }
    }
    for (b, c) in breath.iter_mut().zip(counts) {
        *b = if c > 0 { *b / c as f32 } else { f32::NAN };
    }
    let cost = Cost {
        total: shape / n + LEVEL_WEIGHT * level_ms + ANCHOR_WEIGHT * prior / n,
        shape_db: (shape / n).sqrt(),
        level_db: level_ms.sqrt(),
        balance_db: balance_ms.sqrt(),
        breath,
        unusual_breath: ANCHOR_SD * (prior / n).sqrt(),
    };
    let found = |(distance_db, breath, level_db)| TargetMatch { distance_db, breath, level_db };
    (cost, matched.into_iter().map(found).collect())
}

/// Breath at which the analytic model's harmonic shape best matches `rec`.
pub fn best_breath(p: &Profile, note: u8, rec: &Spectrum, max_hz: f32) -> f32 {
    let model = SteadyModel::new(p, note, SR);
    let mut amps = Vec::new();
    let mut best = (f32::INFINITY, 64.0);
    for i in BREATHS {
        let breath = (i as f32 * BREATH_STEP).min(127.0);
        model.amplitudes(p, breath, &mut amps);
        let d = distance(rec, &amps, max_hz);
        if d < best.0 {
            best = (d, breath);
        }
    }
    best.1
}

/// Same weighting as `compare::shape_distance`, against analytic model amplitudes.
fn distance(rec: &Spectrum, amps: &[f32], max_hz: f32) -> f32 {
    let model_power: f32 = amps.iter().map(|a| a * a * 0.5).sum::<f32>().max(1e-20);
    let (mut sum, mut weight) = (0.0, 0.0);
    for k in 1..=rec.harmonics.len() {
        if k as f32 * rec.f0 > max_hz {
            break;
        }
        let a = amps.get(k - 1).copied().unwrap_or(0.0);
        let m = (10.0 * ((a * a * 0.5).max(1e-20) / model_power).log10()).max(FLOOR_DB);
        let d = rec.relative_db(k).max(FLOOR_DB) - m;
        let w = 1.0 / k as f32;
        sum += w * d * d;
        weight += w;
    }
    if weight > 0.0 {
        (sum / weight).sqrt()
    } else {
        f32::INFINITY
    }
}

fn power_db(amps: &[f32]) -> f32 {
    10.0 * amps.iter().map(|a| a * a * 0.5).sum::<f32>().max(1e-20).log10()
}

/// One fitted dimension: a getter/setter into `Profile` and its legal range.
struct Param {
    lo: f32,
    hi: f32,
    log: bool,
    get: fn(&Profile) -> f32,
    set: fn(&mut Profile, f32),
}

macro_rules! param {
    ($lo:expr, $hi:expr, $log:expr, $($field:tt)+) => {
        Param { lo: $lo, hi: $hi, log: $log, get: |p| p.$($field)+, set: |p, v| p.$($field)+ = v }
    };
}

fn params(start: &Profile) -> Vec<Param> {
    let mut v = vec![
        param!(0.3, 2.5, false, slope),
        param!(500.0, 8000.0, true, cutoff_hz),
        param!(0.0, 1.0, false, cutoff_track),
        param!(3.0, 24.0, false, rolloff_db_oct),
        param!(0.05, 0.9, false, soft_brightness),
        param!(0.3, 2.5, false, kappa),
        param!(0.6, 2.5, false, loudness_exp),
        param!(0.5, 2.0, false, breath_curve),
        param!(150.0, 6000.0, true, formants[0].hz),
        param!(-6.0, 15.0, false, formants[0].db),
        param!(0.15, 1.2, false, formants[0].octaves),
        param!(150.0, 6000.0, true, formants[1].hz),
        param!(-6.0, 15.0, false, formants[1].db),
        param!(0.15, 1.2, false, formants[1].octaves),
        param!(150.0, 6000.0, true, formants[2].hz),
        param!(-6.0, 15.0, false, formants[2].db),
        param!(0.15, 1.2, false, formants[2].octaves),
    ];
    if start.highpass_hz > 0.0 {
        v.push(param!(40.0, 600.0, true, highpass_hz));
    }
    if start.brass_amount > 0.0 {
        v.push(param!(0.3, 0.95, false, brass_threshold));
        v.push(param!(0.0, 1.5, false, brass_amount));
    }
    if start.even_db != 0.0 {
        v.push(param!(-35.0, 0.0, false, even_db));
        v.push(param!(-35.0, 0.0, false, even_db_upper));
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

pub struct Fit {
    pub profile: Profile,
    pub before: Cost,
    pub after: Cost,
    pub evaluations: usize,
}

/// Searches the unit cube of all fitted parameters on all processors, then finishes with Nelder–Mead.
pub fn fit_harmonics(start: &Profile, targets: &[Target], max_hz: f32, evaluations: usize) -> Fit {
    let ps = params(start);
    let apply = |u: &[f32]| {
        let mut p = *start;
        for (param, &x) in ps.iter().zip(u) {
            (param.set)(&mut p, from_unit(param, x));
        }
        p
    };
    let f = |u: &[f32]| cost(&apply(u), targets, max_hz).total;
    let x0: Vec<f32> = ps.iter().map(|p| to_unit(p, (p.get)(start))).collect();
    // A wide search that is not stopped by the first valley, then a local finish.
    let wide = evaluations * 4 / 5;
    let (x, _) = minimize(&|u, _| f(u), None, &x0, 0.2, wide, |_, _, _| {});
    let (x, finish) = nelder_mead(&f, &x, 0.03, evaluations - wide);
    let used = wide + finish;
    let profile = apply(&x);
    Fit { before: cost(start, targets, max_hz), after: cost(&profile, targets, max_hz), profile, evaluations: used }
}

pub fn nelder_mead(f: &dyn Fn(&[f32]) -> f32, start: &[f32], step: f32, budget: usize) -> (Vec<f32>, usize) {
    let dim = start.len();
    let mut simplex: Vec<(Vec<f32>, f32)> = (0..=dim)
        .map(|i| {
            let mut x = start.to_vec();
            if i > 0 {
                x[i - 1] = if x[i - 1] + step <= 1.0 { x[i - 1] + step } else { x[i - 1] - step };
            }
            let v = f(&x);
            (x, v)
        })
        .collect();
    let mut evals = dim + 1;
    let clamp = |x: Vec<f32>| x.into_iter().map(|v| v.clamp(0.0, 1.0)).collect::<Vec<_>>();
    while evals < budget {
        simplex.sort_by(|a, b| a.1.total_cmp(&b.1));
        let centroid: Vec<f32> =
            (0..dim).map(|j| simplex[..dim].iter().map(|(x, _)| x[j]).sum::<f32>() / dim as f32).collect();
        let worst = simplex[dim].clone();
        let along = |t: f32| clamp(centroid.iter().zip(&worst.0).map(|(c, w)| c + t * (c - w)).collect());
        let reflected = along(1.0);
        let fr = f(&reflected);
        evals += 1;
        if fr < simplex[0].1 {
            let expanded = along(2.0);
            let fe = f(&expanded);
            evals += 1;
            simplex[dim] = if fe < fr { (expanded, fe) } else { (reflected, fr) };
        } else if fr < simplex[dim - 1].1 {
            simplex[dim] = (reflected, fr);
        } else {
            let contracted = along(if fr < worst.1 { 0.5 } else { -0.5 });
            let fc = f(&contracted);
            evals += 1;
            if fc < worst.1.min(fr) {
                simplex[dim] = (contracted, fc);
            } else {
                let best = simplex[0].0.clone();
                for (x, v) in simplex.iter_mut().skip(1) {
                    *x = best.iter().zip(x.iter()).map(|(b, xi)| b + 0.5 * (xi - b)).collect();
                    *v = f(x);
                }
                evals += dim;
            }
        }
    }
    simplex.sort_by(|a, b| a.1.total_cmp(&b.1));
    (simplex.swap_remove(0).0, evals)
}

/// Least-squares correction of noise level, pitch exponent, and breath exponent from
/// (recorded, rendered-match) pairs. Returns the corrected profile and the RMS residual before/after.
pub fn fit_noise(p: &Profile, pairs: &[(&Spectrum, &Match)]) -> (Profile, f32, f32) {
    let ref_hz = midi_hz(p.ref_note);
    let rows: Vec<([f64; 3], f64)> = pairs
        .iter()
        .filter(|(_, m)| m.breath > 0)
        .map(|(rec, m)| {
            let x = [1.0, (rec.f0 / ref_hz).log2() as f64, (m.breath as f64 / 127.0).ln()];
            (x, (rec.noise_to_tone_db() - m.model.noise_to_tone_db()) as f64)
        })
        .collect();
    let before = rms(rows.iter().map(|r| r.1));
    let Some(beta) = least_squares(&rows) else { return (*p, before, before) };
    let after = rms(rows.iter().map(|(x, y)| y - (0..3).map(|j| beta[j] * x[j]).sum::<f64>()));
    // Noise amplitude in dB: 20·log10(level) + 20·log10(2)·pitch_exp·octaves + (20/ln 10)·breath_exp·ln(b).
    let mut out = *p;
    out.noise_level = (p.noise_level * 10f64.powf(beta[0] / 20.0) as f32).clamp(0.0, 1.0);
    out.noise_pitch_exp = (p.noise_pitch_exp as f64 + beta[1] / (20.0 * 2f64.log10())).clamp(-1.0, 3.0) as f32;
    out.noise_breath_exp = (p.noise_breath_exp as f64 + beta[2] * 10f64.ln() / 20.0).clamp(0.5, 4.0) as f32;
    (out, before, after)
}

fn rms(values: impl Iterator<Item = f64>) -> f32 {
    let (sum, n) = values.fold((0.0, 0), |(s, n), v| (s + v * v, n + 1));
    if n > 0 {
        (sum / n as f64).sqrt() as f32
    } else {
        0.0
    }
}

/// Solves the 3×3 normal equations; None if singular.
pub(crate) fn least_squares(rows: &[([f64; 3], f64)]) -> Option<[f64; 3]> {
    let mut a = [[0.0f64; 4]; 3];
    for (x, y) in rows {
        for i in 0..3 {
            for j in 0..3 {
                a[i][j] += x[i] * x[j];
            }
            a[i][3] += x[i] * y;
        }
    }
    for col in 0..3 {
        let pivot = (col..3).max_by(|&i, &j| a[i][col].abs().total_cmp(&a[j][col].abs()))?;
        a.swap(col, pivot);
        if a[col][col].abs() < 1e-9 {
            return None;
        }
        for row in 0..3 {
            if row != col {
                let factor = a[row][col] / a[col][col];
                let pivot_row = a[col];
                for (v, p) in a[row].iter_mut().zip(pivot_row).skip(col) {
                    *v -= factor * p;
                }
            }
        }
    }
    Some([a[0][3] / a[0][0], a[1][3] / a[1][1], a[2][3] / a[2][2]])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::compare::{anechoic, model_spectrum};
    use crate::instrument::{Formant, CLARINET, TENOR_SAX};

    #[test]
    fn fit_recovers_a_shifted_formant() {
        let truth = anechoic(&TENOR_SAX);
        let mut start = truth;
        start.formants[0] = Formant { hz: 350.0, ..truth.formants[0] };
        start.slope = 1.3;
        let targets: Vec<Target> =
            [(45u8, "pp", 40u8), (52, "mf", 85), (59, "ff", 120), (52, "pp", 40), (59, "mf", 85)]
                .iter()
                .map(|&(note, dynamic, breath)| Target {
                    note,
                    dynamic,
                    spectrum: model_spectrum(&truth, note, breath, 8000.0),
                })
                .collect();
        let fit = fit_harmonics(&start, &targets, 8000.0, 1500);
        assert!(fit.after.total < fit.before.total * 0.3, "{:?} -> {:?}", fit.before, fit.after);
        assert!(fit.after.shape_db < 1.5, "shape {}", fit.after.shape_db);
    }

    #[test]
    fn noise_regression_is_exact_on_a_known_offset() {
        let p = anechoic(&CLARINET);
        let rec = model_spectrum(&p, 62, 80, 8000.0);
        let quieter = Profile { noise_level: p.noise_level * 0.5, ..p };
        let m = Match { breath: 80, distance_db: 0.0, model: model_spectrum(&quieter, 62, 80, 8000.0) };
        let other = model_spectrum(&p, 74, 100, 8000.0);
        let m2 = Match { breath: 100, distance_db: 0.0, model: model_spectrum(&quieter, 74, 100, 8000.0) };
        let other_low = model_spectrum(&p, 50, 40, 8000.0);
        let m3 = Match { breath: 40, distance_db: 0.0, model: model_spectrum(&quieter, 50, 40, 8000.0) };
        let (fitted, before, after) = fit_noise(&quieter, &[(&rec, &m), (&other, &m2), (&other_low, &m3)]);
        assert!(before > 5.0 && after < 0.5, "residual {before} -> {after}");
        assert!((fitted.noise_level / p.noise_level - 1.0).abs() < 0.1, "level {}", fitted.noise_level);
    }
}
