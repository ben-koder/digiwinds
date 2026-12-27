//! Transients: how a note starts and ends, measured with 1 ms hops.
//!
//! Per note: time for each of the first harmonics to reach half its steady amplitude (does the
//! spectrum fill in from the bottom, as the power law predicts?), level overshoot (accent),
//! noise in the first 20 ms (tongue release), pitch at 5/15/30 ms (scoop), and the release.
//! The model is rendered with an EWI-like tongued attack and measured the same way.

use super::fit::{best_breath, least_squares};
use super::note::{analyze_notes, dft_power, hann, rms, steady_range, to_db, Note};
use crate::instrument::{Profile, SpectralInstrument};
use crate::synth::midi_hz;
use crate::Instrument;

const HOP_S: f32 = 0.001;
const ONSET_FRACTION: f32 = 0.1;
const SEARCH_BEFORE_S: f32 = 0.1;
const SEARCH_AFTER_S: f32 = 0.4;
const OVERSHOOT_S: f32 = 0.15;
const ONSET_NOISE_S: f32 = 0.02;
const PITCH_AT_MS: [f32; 3] = [5.0, 15.0, 30.0];
const RELEASE_SEARCH_S: f32 = 0.6;
/// Harmonics weaker than this (relative to the total) have no meaningful rise time.
const MIN_HARMONIC_DB: f32 = -35.0;
const MODEL_SR: f32 = 48_000.0;
const MODEL_HOLD_S: f32 = 1.3;
const ACCENT_MAX_RISE_MS: f32 = 25.0;
/// EWI breath CC interval and the breath at which it sends note-on.
const CC_S: f32 = 0.005;
const EWI_THRESHOLD: f32 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transient {
    /// Harmonics 1..=4: ms from the 10 % onset until each first reaches half its steady amplitude.
    pub rise_ms: [f32; 4],
    /// Peak level in the first 150 ms over the steady level, dB.
    pub overshoot_db: f32,
    /// Noise during the first 20 ms relative to the steady harmonic power, dB.
    pub onset_noise_db: f32,
    /// Pitch relative to the steady pitch at 5 / 15 / 30 ms after onset, cents.
    pub onset_cents: [f32; 3],
    /// After the sustain: ms from 50 % to 10 % of the steady level.
    pub release_ms: f32,
}

struct Frame {
    rms: f32,
    harmonics: [f32; 4],
    noise: f32,
}

/// Short-window analysis around `centers`; window of three periods (harmonics just resolve).
fn frames(x: &[f32], sr: f32, f0: f32, max_hz: f32, centers: impl Iterator<Item = usize>) -> Vec<(usize, Frame)> {
    let n = ((3.0 * sr / f0) as usize).clamp(128, 4096);
    let window = hann(n);
    let sum_w: f32 = window.iter().sum();
    let sum_w2: f32 = window.iter().map(|w| w * w).sum();
    let limit = max_hz.min(sr * 0.45);
    centers
        .filter(|&c| c >= n / 2 && c - n / 2 + n <= x.len())
        .map(|c| {
            let frame = &x[c - n / 2..c - n / 2 + n];
            let mut harmonics = [0.0; 4];
            for (k, h) in harmonics.iter_mut().enumerate() {
                let f = (k + 1) as f32 * f0;
                if f < limit {
                    *h = 2.0 * dft_power(frame, &window, f / sr).sqrt() / sum_w;
                }
            }
            let mut noise = 0.0;
            let mut mid = 1.5 * f0;
            while mid < limit {
                noise += dft_power(frame, &window, mid / sr) / sum_w2 * 2.0 * f0 / sr;
                mid += f0;
            }
            (c, Frame { rms: rms(frame), harmonics, noise })
        })
        .collect()
}

pub fn analyze_transient(x: &[f32], sr: f32, note: &Note, max_hz: f32) -> Transient {
    let s = &note.spectrum;
    let f0 = s.f0;
    let steady_rms = 10f32.powf(s.level_db / 20.0);
    let hop = ((HOP_S * sr) as usize).max(1);
    let (s0, s1) = steady_range(note.start, note.end, sr);

    let from = note.start.saturating_sub((SEARCH_BEFORE_S * sr) as usize);
    let to = (note.start + (SEARCH_AFTER_S * sr) as usize).min(s0.max(note.start + hop));
    let onset = frames(x, sr, f0, max_hz, (from..to).step_by(hop));
    let t_ref = onset.iter().position(|(_, f)| f.rms >= ONSET_FRACTION * steady_rms);
    let ms = |frames: usize| frames as f32 * hop as f32 / sr * 1000.0;

    let mut rise_ms = [f32::NAN; 4];
    let mut overshoot_db = f32::NAN;
    let mut onset_noise_db = f32::NAN;
    let mut onset_cents = [f32::NAN; 3];
    if let Some(i0) = t_ref {
        for (k, r) in rise_ms.iter_mut().enumerate() {
            if s.relative_db(k + 1) < MIN_HARMONIC_DB {
                continue;
            }
            let half = 0.5 * s.harmonics[k];
            if let Some(i) = onset[i0..].iter().position(|(_, f)| f.harmonics[k] >= half) {
                *r = ms(i);
            }
        }
        let over = &onset[i0..(i0 + (OVERSHOOT_S / HOP_S) as usize).min(onset.len())];
        overshoot_db = to_db(over.iter().map(|(_, f)| f.rms).fold(0.0, f32::max) / steady_rms);
        let early = &onset[i0..(i0 + (ONSET_NOISE_S / HOP_S) as usize).min(onset.len())];
        let noise = early.iter().map(|(_, f)| f.noise).sum::<f32>() / early.len().max(1) as f32;
        onset_noise_db = 10.0 * (noise.max(1e-20) / s.harmonic_power().max(1e-20)).log10();
        let c0 = onset[i0].0;
        for (c, at) in onset_cents.iter_mut().zip(PITCH_AT_MS) {
            let center = c0 + (at / 1000.0 * sr) as usize;
            if let Some(f) = pitch_near(x, sr, f0, center) {
                *c = 1200.0 * (f / f0).log2();
            }
        }
    }

    let tail_to = (s1 + (RELEASE_SEARCH_S * sr) as usize).min(x.len());
    let tail = frames(x, sr, f0, max_hz, (s1..tail_to).step_by(hop));
    let release_ms = tail
        .iter()
        .position(|(_, f)| f.rms < 0.5 * steady_rms)
        .and_then(|a| tail[a..].iter().position(|(_, f)| f.rms < 0.1 * steady_rms).map(ms))
        .unwrap_or(f32::NAN);

    Transient { rise_ms, overshoot_db, onset_noise_db, onset_cents, release_ms }
}

/// Period near 1/f0 (±3 semitones) from the minimum of the difference function; no octave errors.
fn pitch_near(x: &[f32], sr: f32, f0: f32, center: usize) -> Option<f32> {
    let tau_lo = (sr / (f0 * 1.19)).floor() as usize;
    let tau_hi = (sr / (f0 * 0.84)).ceil() as usize;
    let n = 2 * tau_hi;
    let start = center.checked_sub(n / 2)?;
    if start + n + tau_hi + 2 > x.len() || tau_lo < 2 {
        return None;
    }
    let seg = &x[start..start + n + tau_hi + 2];
    let d = |tau: usize| (0..n).map(|i| (seg[i] - seg[i + tau]).powi(2)).sum::<f32>();
    let values: Vec<f32> = (tau_lo - 1..=tau_hi + 1).map(d).collect();
    let best = (1..values.len() - 1).min_by(|&a, &b| values[a].total_cmp(&values[b]))?;
    let (a, b, c) = (values[best - 1], values[best], values[best + 1]);
    let shift = if a - 2.0 * b + c > 0.0 { 0.5 * (a - c) / (a - 2.0 * b + c) } else { 0.0 };
    Some(sr / ((tau_lo - 1 + best) as f32 + shift))
}

/// The model played like an EWI: breath ramps up over `ramp_ms` (CC every 5 ms, note-on at the
/// threshold), holds for `hold_s`, then ramps down over 40 ms (note-off at the threshold).
pub fn render_played(profile: &Profile, note: u8, breath: f32, ramp_ms: f32, hold_s: f32) -> Vec<f32> {
    let mut inst = SpectralInstrument::new(MODEL_SR, profile);
    let step = (CC_S * MODEL_SR) as usize;
    let mut out = Vec::new();
    let mut block = vec![0.0; step];
    let mut play = |inst: &mut SpectralInstrument, out: &mut Vec<f32>| {
        inst.render(&mut block);
        out.extend_from_slice(&block);
    };
    for _ in 0..10 {
        play(&mut inst, &mut out);
    }
    let (mut sounding, mut t) = (false, 0.0);
    let ramp_s = (ramp_ms / 1000.0).max(CC_S);
    let release_s = 0.04;
    let total = ramp_s + hold_s + release_s;
    while t < total + 0.5 {
        let level = if t < ramp_s {
            breath * (t + CC_S) / ramp_s
        } else if t < ramp_s + hold_s {
            breath
        } else {
            (breath * (1.0 - (t - ramp_s - hold_s) / release_s)).max(0.0)
        };
        inst.midi(0xb0, 2, level.round().clamp(0.0, 127.0) as u8);
        match (level > EWI_THRESHOLD, sounding) {
            (true, false) => inst.midi(0x90, note, 100),
            (false, true) => inst.midi(0x80, note, 0),
            _ => {}
        }
        sounding = level > EWI_THRESHOLD;
        play(&mut inst, &mut out);
        t += CC_S;
    }
    out
}

/// Recorded note vs the model played at the breath matching its steady spectrum.
pub fn model_transient(profile: &Profile, rec: &Note, ramp_ms: f32, max_hz: f32) -> Option<(f32, Transient)> {
    let breath = best_breath(profile, rec.midi(), &rec.spectrum, max_hz);
    let buf = render_played(profile, rec.midi(), breath, ramp_ms, MODEL_HOLD_S);
    let notes = analyze_notes(&buf, MODEL_SR, max_hz);
    let note = notes.into_iter().max_by(|a, b| (a.end - a.start).cmp(&(b.end - b.start)))?;
    Some((breath, analyze_transient(&buf, MODEL_SR, &note, max_hz)))
}

/// Recorded and modelled transients of one note.
#[derive(Debug, Clone, Copy)]
pub struct Pair {
    pub note: u8,
    pub dynamic: &'static str,
    pub breath: f32,
    pub rec: Transient,
    pub model: Transient,
}

/// Closed-form updates, iterated: attack time and its pitch exponent from a log-log regression
/// of the fundamental's rise time, tongue noise from the onset-noise offset, scoop from the
/// 5 ms pitch offset. Articulation reads the tongued attack of a fast EWI breath ramp.
pub fn fit_attack(
    start: &Profile,
    recs: &[(&'static str, Note, Transient)],
    ramp_ms: f32,
    max_hz: f32,
    iterations: usize,
) -> (Profile, Vec<Pair>, Vec<Pair>) {
    let evaluate = |p: &Profile| -> Vec<Pair> {
        let pairs: Vec<Option<Pair>> = std::thread::scope(|scope| {
            let handles: Vec<_> = recs
                .chunks(recs.len().div_ceil(threads()).max(1))
                .map(|part| {
                    scope.spawn(move || {
                        part.iter()
                            .map(|(dynamic, note, rec)| {
                                model_transient(p, note, ramp_ms, max_hz).map(|(breath, model)| Pair {
                                    note: note.midi(),
                                    dynamic,
                                    breath,
                                    rec: *rec,
                                    model,
                                })
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
        });
        pairs.into_iter().flatten().collect()
    };
    let before = evaluate(start);
    let mut p = *start;
    let mut pairs = before.clone();
    let ref_hz = midi_hz(p.ref_note);
    let trace = std::env::var_os("DW_FIT_TRACE").is_some();
    for iteration in 0..iterations {
        if trace {
            eprintln!(
                "iter {iteration}: attack_ms {:.1} pitch_exp {:.2} drive_exp {:.2} accent {:.1} | rise1 rec {:.1} model {:.1} | breath median {:.0}",
                p.attack_ms,
                p.attack_pitch_exp,
                p.attack_drive_exp,
                p.accent_db,
                median(pairs.iter().map(|q| q.rec.rise_ms[0])),
                median(pairs.iter().map(|q| q.model.rise_ms[0])),
                median(pairs.iter().map(|q| q.breath)),
            );
        }
        // Rise time ∝ attack_ms · rel^-pitch_exp · drive^-drive_exp: linear in log2 space.
        let rows: Vec<([f64; 3], f64)> = pairs
            .iter()
            .filter(|q| q.rec.rise_ms[0] > 0.0 && q.model.rise_ms[0] > 0.0)
            .map(|q| {
                let rel = (midi_hz(q.note as f32) / ref_hz).log2() as f64;
                let drive = ((q.breath / 127.0).powf(p.breath_curve).max(0.05)).log2() as f64;
                ([1.0, rel, drive], (q.rec.rise_ms[0] / q.model.rise_ms[0]).log2() as f64)
            })
            .collect();
        // Damped, capped steps: the rise-time response is strongly nonlinear near the breath-ramp limit.
        // After clamping the exponents, the level term is re-solved so the applied change stays consistent.
        let step = |x: f64, cap: f64| (0.7 * x).clamp(-cap, cap) as f32;
        if let Some([_, pitch, drive]) = least_squares(&rows) {
            let pe = (p.attack_pitch_exp - step(pitch, 0.4)).clamp(0.0, 1.5);
            let de = (p.attack_drive_exp - step(drive, 0.5)).clamp(0.0, 3.0);
            let (dpe, dde) = ((pe - p.attack_pitch_exp) as f64, (de - p.attack_drive_exp) as f64);
            let level = rows.iter().map(|(x, y)| 0.7 * y + dpe * x[1] + dde * x[2]).sum::<f64>() / rows.len() as f64;
            p.attack_ms = (p.attack_ms * 2f32.powf(level.clamp(-1.0, 1.0) as f32)).clamp(1.0, 150.0);
            (p.attack_pitch_exp, p.attack_drive_exp) = (pe, de);
        }
        // Onset noise amplitude ∝ tongue_noise · breath^exp: 20·log10 terms are linear in ln(breath).
        let rows: Vec<([f64; 3], f64)> = pairs
            .iter()
            .filter(|q| q.rec.onset_noise_db.is_finite() && q.model.onset_noise_db.is_finite())
            .map(|q| {
                ([1.0, (q.breath as f64 / 127.0).ln(), 0.0], (q.rec.onset_noise_db - q.model.onset_noise_db) as f64)
            })
            .collect();
        if let Some([level, breath]) = line_fit(&rows.iter().map(|(x, y)| ([x[0], x[1]], *y)).collect::<Vec<_>>()) {
            p.tongue_noise = (p.tongue_noise.max(0.02) * 10f32.powf(level as f32 / 20.0)).clamp(0.0, 3.0);
            p.tongue_breath_exp =
                (p.tongue_breath_exp + breath as f32 * std::f32::consts::LN_10 / 20.0).clamp(0.0, 4.0);
        }
        // Overshoot only means something when both attacks complete well inside the 150 ms window;
        // with slow attacks (flute) an "accent" would just trade off against attack time.
        let fast: Vec<&Pair> = pairs
            .iter()
            .filter(|q| q.rec.rise_ms[0] < ACCENT_MAX_RISE_MS && q.model.rise_ms[0] < ACCENT_MAX_RISE_MS)
            .collect();
        let over = if fast.len() * 3 >= pairs.len() {
            median(fast.iter().map(|q| q.rec.overshoot_db - q.model.overshoot_db))
        } else {
            f32::NAN
        };
        // Chiff: the octave partial leading the fundamental at onset.
        if p.chiff > 0.0 {
            let lead = |t: &Transient| t.rise_ms[0] - t.rise_ms[1];
            let (rec_lead, mod_lead) =
                (median(pairs.iter().map(|q| lead(&q.rec))), median(pairs.iter().map(|q| lead(&q.model))));
            if mod_lead > rec_lead + 10.0 {
                p.chiff *= 0.5;
            } else if mod_lead < rec_lead - 10.0 {
                p.chiff = (p.chiff * 1.25).min(1.5);
            }
        }
        if over.is_finite() {
            p.accent_db = (p.accent_db + (0.7 * over).clamp(-3.0, 3.0)).clamp(0.0, 12.0);
        }
        // Breathy onsets (flute) give meaningless pitch; only trust estimates within ±100 cents,
        // and only fit a scoop when every dynamic agrees on its direction.
        let plausible = |c: f32| c.abs() < 100.0;
        let valid: Vec<&Pair> =
            pairs.iter().filter(|q| plausible(q.rec.onset_cents[0]) && plausible(q.model.onset_cents[0])).collect();
        let by_dynamic: Vec<f32> = ["pp", "p", "mp", "mf", "f", "ff"]
            .iter()
            .map(|d| median(valid.iter().filter(|q| q.dynamic == *d).map(|q| q.rec.onset_cents[0])))
            .filter(|c| c.is_finite())
            .collect();
        let consistent = by_dynamic.iter().all(|c| *c < -3.0) || by_dynamic.iter().all(|c| *c > 3.0);
        if valid.len() >= pairs.len() / 2 && consistent {
            let rec_c = median(valid.iter().map(|q| q.rec.onset_cents[0]));
            let mod_c = median(valid.iter().map(|q| q.model.onset_cents[0]));
            // The 5 ms offset is linear in scoop_cents; step by the offset, scaled by the measured slope.
            let gain = if p.scoop_cents.abs() > 1.0 && mod_c.abs() > 0.5 { -mod_c / p.scoop_cents } else { 0.6 };
            p.scoop_cents = (p.scoop_cents + (mod_c - rec_c) / gain.max(0.1)).clamp(-30.0, 80.0);
        }
        pairs = evaluate(&p);
    }
    (p, before, pairs)
}

fn threads() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get())
}

pub fn median(values: impl Iterator<Item = f32>) -> f32 {
    let mut v: Vec<f32> = values.filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return f32::NAN;
    }
    v.sort_by(f32::total_cmp);
    v[v.len() / 2]
}

/// Least-squares line y = a + b·x over rows ([1, x], y).
fn line_fit(rows: &[([f64; 2], f64)]) -> Option<[f64; 2]> {
    let n = rows.len() as f64;
    if n < 3.0 {
        return None;
    }
    let (sx, sy) = rows.iter().fold((0.0, 0.0), |(a, b), (x, y)| (a + x[1], b + y));
    let (mx, my) = (sx / n, sy / n);
    let (sxx, sxy) =
        rows.iter().fold((0.0, 0.0), |(a, b), (x, y)| (a + (x[1] - mx).powi(2), b + (x[1] - mx) * (y - my)));
    let slope = if sxx > 1e-9 { sxy / sxx } else { 0.0 };
    Some([my - slope * mx, slope])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::compare::anechoic;
    use crate::instrument::{CLARINET, TRUMPET};

    const SR: f32 = 44_100.0;

    /// Two harmonics; the second starts 20 ms later. 0.5 s silence, 1 s tone, silence.
    fn staggered(f0: f32) -> Vec<f32> {
        let mut x = vec![0.0; (0.5 * SR) as usize];
        for i in 0..(1.0 * SR) as usize {
            let t = i as f32 / SR;
            let env = |delay: f32| (1.0 - (-(t - delay).max(0.0) / 0.01).exp()) * if t > delay { 1.0 } else { 0.0 };
            x.push(
                0.3 * env(0.0) * (std::f32::consts::TAU * f0 * t).sin()
                    + 0.15 * env(0.02) * (std::f32::consts::TAU * 2.0 * f0 * t).sin(),
            );
        }
        x.extend(vec![0.0; (0.5 * SR) as usize]);
        x
    }

    #[test]
    fn measures_harmonic_lag_and_steady_pitch() {
        let x = staggered(440.0);
        let notes = analyze_notes(&x, SR, 8000.0);
        assert_eq!(notes.len(), 1);
        let t = analyze_transient(&x, SR, &notes[0], 8000.0);
        let lag = t.rise_ms[1] - t.rise_ms[0];
        assert!((lag - 20.0).abs() < 5.0, "lag {lag} ms ({:?})", t.rise_ms);
        // A fast-growing amplitude biases the 5 ms estimate by a few cents; real scoops are 10–50.
        assert!(t.onset_cents.iter().all(|c| c.abs() < 10.0), "{:?}", t.onset_cents);
        assert!(t.overshoot_db.abs() < 1.5, "overshoot {}", t.overshoot_db);
    }

    #[test]
    fn model_scoop_and_attack_are_visible() {
        let trumpet = anechoic(&TRUMPET);
        let buf = render_played(&trumpet, 67, 100.0, 10.0, 0.6);
        let note = analyze_notes(&buf, MODEL_SR, 8000.0).remove(0);
        let t = analyze_transient(&buf, MODEL_SR, &note, 8000.0);
        assert!(t.onset_cents[0] < -10.0, "trumpet should scoop from below: {:?}", t.onset_cents);
        assert!(t.onset_cents[2] > t.onset_cents[0], "scoop should relax: {:?}", t.onset_cents);
        assert!(t.rise_ms[0] > 2.0 && t.rise_ms[0] < 80.0, "rise {:?}", t.rise_ms);
    }

    #[test]
    fn fit_attack_recovers_a_slower_attack() {
        let truth = Profile { attack_ms: 45.0, ..anechoic(&CLARINET) };
        let recs: Vec<(&'static str, Note, Transient)> =
            [(55u8, 60.0), (62, 110.0), (69, 80.0), (76, 95.0), (60, 70.0)]
                .iter()
                .map(|&(n, breath)| {
                    let buf = render_played(&truth, n, breath, 12.0, 0.6);
                    let note = analyze_notes(&buf, MODEL_SR, 8000.0).remove(0);
                    let t = analyze_transient(&buf, MODEL_SR, &note, 8000.0);
                    ("mf", note, t)
                })
                .collect();
        let start = anechoic(&CLARINET);
        let (fitted, _, _) = fit_attack(&start, &recs, 12.0, 8000.0, 3);
        assert!((fitted.attack_ms / 45.0 - 1.0).abs() < 0.25, "attack_ms {}", fitted.attack_ms);
    }
}
