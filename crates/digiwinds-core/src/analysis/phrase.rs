//! Slurs: pitch transitions inside connected phrases (legato runs, trills).
//!
//! A continuous pitch track (2.5 ms hops) is split into plateaus of one semitone each. Between
//! consecutive plateaus with no silence in between, the transition gives the pitch glide time
//! (10 → 90 % of the interval), the level dip, and whether it was re-articulated (tongued).
//! The model is played as the EWI slurs: new note-on first, old note-off a few ms later.

use super::note::{rms, to_db, yin};
use super::transient::median;
use crate::instrument::{Profile, SpectralInstrument};

const HOP_S: f32 = 0.0025;
const CMND_THRESHOLD: f32 = 0.15;
const CMND_VOICED: f32 = 0.35;
/// Frames further than this from their semitone are in transition.
const PLATEAU_TOLERANCE: f32 = 0.35;
const MIN_PLATEAU_S: f32 = 0.03;
const MAX_GAP_S: f32 = 0.12;
/// A dip deeper than this means the note was re-articulated, not slurred.
pub(super) const ARTICULATED_DB: f32 = -20.0;
const LEVEL_WINDOW_S: f32 = 0.025;
const SOUNDING_DB: f32 = -30.0;
const MODEL_SR: f32 = 48_000.0;
const MODEL_NOTE_S: f32 = 0.35;
/// The EWI sends the new note-on and old note-off back-to-back (~1 ms on DIN/USB, 0 ms over BLE).
const EWI_KEY_OVERLAP_S: f32 = 0.001;
const MAX_STEPS: usize = 200;

#[derive(Debug, Clone, Copy)]
pub struct TrackFrame {
    /// MIDI pitch; NaN when unvoiced.
    pub pitch: f32,
    pub rms: f32,
    /// Sample index at the middle of the analysis window.
    pub center: usize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transition {
    pub from: u8,
    pub to: u8,
    /// Seconds into the recording.
    pub at_s: f32,
    /// Pitch travel time from 10 % to 90 % of the interval.
    pub glide_ms: f32,
    /// Lowest level during the transition relative to the neighbouring notes, dB.
    pub dip_db: f32,
    pub articulated: bool,
}

impl Transition {
    pub fn interval(&self) -> i32 {
        self.to as i32 - self.from as i32
    }
}

/// Pitch track with a period search limited to the phrase's range (from a coarse YIN pass).
pub fn pitch_track(x: &[f32], sr: f32) -> (Vec<TrackFrame>, f32) {
    let hop = ((HOP_S * sr) as usize).max(1);
    let coarse: Vec<f32> = x
        .chunks(4096)
        .filter(|c| c.len() == 4096 && to_db(rms(c)) > to_db(peak_rms(x)) + SOUNDING_DB)
        .filter_map(|c| yin(c, sr))
        .collect();
    if coarse.is_empty() {
        return (Vec::new(), HOP_S);
    }
    let mut sorted = coarse.clone();
    sorted.sort_by(f32::total_cmp);
    let f_lo = sorted[sorted.len() / 20] / 1.19;
    let f_hi = sorted[sorted.len() - 1 - sorted.len() / 20] * 1.19;
    let tau_lo = ((sr / f_hi).floor() as usize).max(2);
    let tau_hi = (sr / f_lo).ceil() as usize;
    let n = 2 * tau_hi;
    let mut frames = Vec::new();
    let mut d = vec![0.0f32; tau_hi + 2];
    let mut pos = 0;
    while pos + n + tau_hi + 2 <= x.len() {
        let seg = &x[pos..pos + n + tau_hi + 2];
        for (tau, v) in d.iter_mut().enumerate().skip(1) {
            *v = (0..n).map(|i| (seg[i] - seg[i + tau]).powi(2)).sum();
        }
        frames.push(TrackFrame {
            pitch: pick_period(&d, tau_lo, tau_hi).map_or(f32::NAN, |t| 69.0 + 12.0 * (sr / t / 440.0).log2()),
            rms: rms(&seg[..n]),
            center: pos + n / 2,
        });
        pos += hop;
    }
    (frames, hop as f32 / sr)
}

fn peak_rms(x: &[f32]) -> f32 {
    x.chunks(4096).map(rms).fold(0.0, f32::max)
}

/// YIN cumulative-mean-normalized minimum within [tau_lo, tau_hi], with parabolic refinement.
fn pick_period(d: &[f32], tau_lo: usize, tau_hi: usize) -> Option<f32> {
    let mut cmnd = vec![1.0f32; d.len()];
    let mut running = 0.0;
    for tau in 1..d.len() {
        running += d[tau];
        cmnd[tau] = if running > 0.0 { d[tau] * tau as f32 / running } else { 1.0 };
    }
    let mut best = None;
    let mut tau = tau_lo.max(1);
    while tau <= tau_hi {
        if cmnd[tau] < CMND_THRESHOLD {
            while tau < tau_hi && cmnd[tau + 1] < cmnd[tau] {
                tau += 1;
            }
            best = Some(tau);
            break;
        }
        tau += 1;
    }
    let best = best.or_else(|| {
        (tau_lo..=tau_hi).min_by(|&a, &b| cmnd[a].total_cmp(&cmnd[b])).filter(|&t| cmnd[t] < CMND_VOICED)
    })?;
    if best == 0 || best + 1 >= d.len() {
        return Some(best as f32);
    }
    let (a, b, c) = (cmnd[best - 1], cmnd[best], cmnd[best + 1]);
    let shift = if a - 2.0 * b + c > 0.0 { 0.5 * (a - c) / (a - 2.0 * b + c) } else { 0.0 };
    Some(best as f32 + shift.clamp(-1.0, 1.0))
}

/// Median deviation from equal temperament (players and recordings are rarely at A440).
fn tuning(track: &[TrackFrame]) -> f32 {
    let t = median(track.iter().filter(|f| f.pitch.is_finite()).map(|f| f.pitch - f.pitch.round()));
    if t.is_finite() {
        t
    } else {
        0.0
    }
}

/// Plateaus: runs of voiced, sounding frames on one semitone (after the phrase's tuning offset).
fn plateaus(track: &[TrackFrame], hop_s: f32, tuning: f32) -> Vec<(usize, usize, u8)> {
    let loud = to_db(track.iter().map(|f| f.rms).fold(0.0, f32::max)) + SOUNDING_DB;
    let semitone = |f: &TrackFrame| -> Option<u8> {
        let p = f.pitch - tuning;
        (p.is_finite() && to_db(f.rms) > loud && (p - p.round()).abs() < PLATEAU_TOLERANCE)
            .then(|| p.round().clamp(0.0, 127.0) as u8)
    };
    let min = (MIN_PLATEAU_S / hop_s) as usize;
    let mut out = Vec::new();
    let mut i = 0;
    while i < track.len() {
        let Some(q) = semitone(&track[i]) else {
            i += 1;
            continue;
        };
        let start = i;
        while i < track.len() && semitone(&track[i]) == Some(q) {
            i += 1;
        }
        if i - start >= min {
            out.push((start, i, q));
        }
    }
    out
}

pub fn transitions(track: &[TrackFrame], hop_s: f32) -> Vec<Transition> {
    let tuning = tuning(track);
    let plateaus = plateaus(track, hop_s, tuning);
    let level = |range: std::ops::Range<usize>| median(track[range].iter().map(|f| to_db(f.rms)));
    let window = ((LEVEL_WINDOW_S / hop_s) as usize).max(1);
    plateaus
        .windows(2)
        .filter(|w| w[0].2 != w[1].2 && (w[1].0 - w[0].1) as f32 * hop_s <= MAX_GAP_S)
        .filter_map(|w| {
            let ((a0, a1, from), (b0, b1, to)) = (w[0], w[1]);
            let (pa, pb) = (from as f32 + tuning, to as f32 + tuning);
            let frac = |f: &TrackFrame| (f.pitch - pa) / (pb - pa);
            // Search from inside plateau A to inside plateau B, so the whole pitch move is seen.
            let lo = a1.saturating_sub(window).max(a0);
            let hi = (b0 + window).min(b1);
            let t10 = (lo..hi).find(|&j| frac(&track[j]) >= 0.1)?;
            let t90 = (t10..hi).find(|&j| frac(&track[j]) >= 0.9)?;
            let neighbours = 0.5 * (level(a1.saturating_sub(window).max(a0)..a1) + level(b0..(b0 + window).min(b1)));
            let lowest = track[lo..hi].iter().map(|f| to_db(f.rms)).fold(f32::INFINITY, f32::min);
            let dip_db = lowest - neighbours;
            Some(Transition {
                from,
                to,
                at_s: t10 as f32 * hop_s,
                glide_ms: (t90 - t10) as f32 * hop_s * 1000.0,
                dip_db,
                articulated: dip_db < ARTICULATED_DB,
            })
        })
        .collect()
}

pub fn analyze_phrase(x: &[f32], sr: f32) -> Vec<Transition> {
    let (track, hop_s) = pitch_track(x, sr);
    transitions(&track, hop_s)
}

/// The model slurring `from` → `to` at a steady `breath`, measured like a recording.
pub fn model_slur(profile: &Profile, from: u8, to: u8, breath: u8) -> Option<Transition> {
    instrument_slur(&mut SpectralInstrument::new(MODEL_SR, profile), from, to, breath)
}

/// Any instrument slurred like an EWI (new note-on, old note-off a few ms later), measured as
/// the recordings are.
pub fn instrument_slur(inst: &mut dyn crate::Instrument, from: u8, to: u8, breath: u8) -> Option<Transition> {
    let mut out = Vec::new();
    let play = |inst: &mut dyn crate::Instrument, seconds: f32, out: &mut Vec<f32>| {
        let mut buf = vec![0.0; (seconds * MODEL_SR) as usize];
        inst.render(&mut buf);
        out.extend_from_slice(&buf);
    };
    inst.midi(0xb0, 2, breath);
    inst.midi(0x90, from, 100);
    play(inst, MODEL_NOTE_S, &mut out);
    let switch_s = out.len() as f32 / MODEL_SR;
    inst.midi(0x90, to, 100);
    play(inst, EWI_KEY_OVERLAP_S, &mut out);
    inst.midi(0x80, from, 0);
    play(inst, MODEL_NOTE_S, &mut out);
    analyze_phrase(&out, MODEL_SR)
        .into_iter()
        .filter(|t| t.from == from && t.to == to)
        .min_by(|a, b| (a.at_s - switch_s).abs().total_cmp(&(b.at_s - switch_s).abs()))
}

#[derive(Debug, Clone, Copy)]
pub struct SlurPair {
    pub rec: Transition,
    pub model: Transition,
    /// More than 2 semitones: an oscillation-regime change, not a glide.
    pub leap: bool,
}

const OCTAVE_SEED_RANGE: (f32, f32) = (0.3, 0.95);

/// Fits `slur_ms` (step glide time), `slur_dip`, `leap_dip` (3–11 semitones), and `octave_dip` to recorded legato transitions.
/// Dips are in the level domain: level ∝ drive^loudness_exp, and drive dips by (1 − dip).
pub fn fit_slurs(
    start: &Profile,
    recs: &[(Transition, u8)],
    iterations: usize,
) -> (Profile, Vec<SlurPair>, Vec<SlurPair>) {
    // Enough steps for stable medians; keep every leap (they are rarer).
    let steps = recs.iter().filter(|(t, _)| !t.articulated && t.interval().abs() <= 2).count();
    let stride = steps.div_ceil(MAX_STEPS).max(1);
    let mut k = 0;
    let recs: Vec<(Transition, u8)> = recs
        .iter()
        .filter(|(t, _)| !t.articulated)
        .filter(|(t, _)| {
            t.interval().abs() > 2 || {
                k += 1;
                k % stride == 0
            }
        })
        .copied()
        .collect();
    let evaluate = |p: &Profile| -> Vec<SlurPair> {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        std::thread::scope(|scope| {
            let handles: Vec<_> = recs
                .chunks(recs.len().div_ceil(threads).max(1))
                .map(|part| {
                    scope.spawn(move || {
                        part.iter()
                            .filter_map(|(t, breath)| {
                                model_slur(p, t.from, t.to, *breath).map(|m| SlurPair {
                                    rec: *t,
                                    model: m,
                                    leap: t.interval().abs() > 2,
                                })
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
        })
    };
    let before = evaluate(start);
    let mut p = *start;
    let mut pairs = before.clone();
    // Glide time comes from steps (leaps switch at once); step by the local slope.
    let mut previous: Option<(f32, f32)> = None;
    let glide_of = |pairs: &[SlurPair]| {
        median(pairs.iter().filter(|q| !q.leap && q.model.glide_ms > 0.0).map(|q| q.model.glide_ms.log2()))
    };
    for _ in 0..iterations {
        let ratio = median(
            pairs
                .iter()
                .filter(|q| !q.leap && q.rec.glide_ms > 0.0 && q.model.glide_ms > 0.0)
                .map(|q| (q.rec.glide_ms / q.model.glide_ms).log2()),
        );
        let (now_slur, now_glide) = (p.slur_ms.log2(), glide_of(&pairs));
        let gain = match previous {
            Some((s, g)) if (now_slur - s).abs() > 0.05 && now_glide.is_finite() && g.is_finite() => {
                ((now_glide - g) / (now_slur - s)).clamp(0.2, 1.5)
            }
            _ => 0.6,
        };
        previous = Some((now_slur, now_glide));
        if ratio.is_finite() {
            p.slur_ms = (p.slur_ms * 2f32.powf((0.8 * ratio / gain).clamp(-1.5, 1.5))).clamp(2.0, 120.0);
        }
        let dip_step = |dip: f32, rec: f32, model: f32| -> f32 {
            let factor = 10f32.powf((0.7 * (rec - model)).clamp(-6.0, 6.0) / (20.0 * p.loudness_exp.max(0.1)));
            (1.0 - (1.0 - dip) * factor).clamp(0.0, 0.97)
        };
        let plain: Vec<&SlurPair> = pairs.iter().filter(|q| !q.leap).collect();
        let (rec, model) = (median(plain.iter().map(|q| q.rec.dip_db)), median(plain.iter().map(|q| q.model.dip_db)));
        if rec.is_finite() && model.is_finite() {
            p.slur_dip = dip_step(p.slur_dip, rec, model);
        }
        let wide = |q: &&SlurPair| q.rec.interval().abs() >= 12;
        let leaps: Vec<&SlurPair> = pairs.iter().filter(|q| q.leap).filter(|q| !wide(q)).collect();
        if leaps.len() >= 5 {
            let (rec, model) =
                (median(leaps.iter().map(|q| q.rec.dip_db)), median(leaps.iter().map(|q| q.model.dip_db)));
            if rec.is_finite() && model.is_finite() {
                let total = dip_step(p.slur_dip + p.leap_dip, rec, model);
                p.leap_dip = (total - p.slur_dip).clamp(0.0, 0.95);
            }
        }
        let octaves: Vec<&SlurPair> = pairs.iter().filter(wide).collect();
        if octaves.len() >= 5 {
            let (rec, model) =
                (median(octaves.iter().map(|q| q.rec.dip_db)), median(octaves.iter().map(|q| q.model.dip_db)));
            if rec.is_finite() && model.is_finite() {
                let total = dip_step(p.slur_dip + p.octave_dip, rec, model);
                p.octave_dip = (total - p.slur_dip).clamp(-p.slur_dip, 0.95);
                // With no drive dip left the crossfade itself is too deep: start the new regime higher.
                if total <= 1e-3 && rec > model {
                    p.octave_seed =
                        (p.octave_seed + 0.1 * (rec - model)).clamp(OCTAVE_SEED_RANGE.0, OCTAVE_SEED_RANGE.1);
                }
            }
        }
        pairs = evaluate(&p);
    }
    (p, before, pairs)
}

/// Recorded medians (glide ms, dip dB) for steps (1–2 st), leaps (3–11 st), octaves, measured
/// on the Philharmonia legato phrases with `dw-analyze --slurs`.
pub fn slur_reference(instrument: &str) -> Option<[(f32, f32); 3]> {
    Some(match instrument {
        "alto-sax" | "tenor-sax" => [(15.0, -3.3), (2.5, -8.2), (f32::NAN, -1.6)],
        "clarinet" => [(10.0, -2.3), (2.5, -10.8), (f32::NAN, -4.4)],
        "flute" => [(17.5, -3.2), (0.0, -10.3), (f32::NAN, -7.3)],
        "trumpet" => [(20.0, -5.3), (0.0, -14.4), (f32::NAN, -1.9)],
        // Only two octaves in the recordings.
        "french-horn" => [(42.4, -5.1), (49.9, -7.9), (f32::NAN, -0.3)],
        "oboe" => [(20.0, -1.4), (0.0, -1.2), (f32::NAN, -3.1)],
        "bassoon" => [(24.9, -2.0), (0.0, -2.7), (f32::NAN, -4.0)],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::compare::anechoic;
    use crate::instrument::{ALTO_SAX, CLARINET};

    const SR: f32 = 44_100.0;

    /// A4 → B4 → A4 with 20 ms linear pitch glides and a 6 dB dip at each change.
    fn legato() -> Vec<f32> {
        let mut x = Vec::new();
        let mut phase = 0.0f32;
        let total = (1.2 * SR) as usize;
        for i in 0..total {
            let t = i as f32 / SR;
            let seg = |t: f32, at: f32| ((t - at) / 0.02).clamp(0.0, 1.0);
            let pitch = 69.0 + 2.0 * seg(t, 0.4) - 2.0 * seg(t, 0.8);
            let near = |at: f32| (1.0 - ((t - at - 0.01).abs() / 0.02)).max(0.0);
            let gain = 0.3 * 10f32.powf(-6.0 * near(0.4).max(near(0.8)) / 20.0);
            phase += 440.0 * ((pitch - 69.0) / 12.0).exp2() / SR;
            x.push(gain * ((std::f32::consts::TAU * phase).sin() + 0.5 * (2.0 * std::f32::consts::TAU * phase).sin()));
        }
        x
    }

    #[test]
    fn finds_slurs_with_glide_time_and_dip() {
        let ts = analyze_phrase(&legato(), SR);
        assert_eq!(ts.iter().map(|t| (t.from, t.to)).collect::<Vec<_>>(), vec![(69, 71), (71, 69)], "{ts:?}");
        for t in &ts {
            assert!((t.glide_ms - 16.0).abs() < 8.0, "glide {} ms", t.glide_ms);
            assert!(t.dip_db < -3.0 && t.dip_db > -9.0, "dip {} dB", t.dip_db);
            assert!(!t.articulated);
        }
    }

    #[test]
    fn model_slur_follows_slur_ms() {
        let fast = Profile { slur_ms: 5.0, ..anechoic(&ALTO_SAX) };
        let slow = Profile { slur_ms: 30.0, ..anechoic(&ALTO_SAX) };
        let (a, b) = (model_slur(&fast, 62, 64, 85).unwrap(), model_slur(&slow, 62, 64, 85).unwrap());
        assert!(b.glide_ms > 1.3 * a.glide_ms, "fast {} ms, slow {} ms", a.glide_ms, b.glide_ms);
    }

    #[test]
    fn fit_slurs_recovers_glide_and_dip() {
        let truth = Profile { slur_ms: 25.0, slur_dip: 0.35, ..anechoic(&CLARINET) };
        let recs: Vec<(Transition, u8)> = [(60u8, 62u8), (62, 64), (64, 62), (65, 67), (67, 65)]
            .iter()
            .filter_map(|&(a, b)| model_slur(&truth, a, b, 85).map(|t| (t, 85)))
            .collect();
        assert_eq!(recs.len(), 5);
        let (fitted, _, after) = fit_slurs(&anechoic(&CLARINET), &recs, 5);
        let glide = median(after.iter().map(|q| q.model.glide_ms / q.rec.glide_ms.max(1.0)));
        let dip = median(after.iter().map(|q| q.model.dip_db - q.rec.dip_db));
        assert!((glide - 1.0).abs() < 0.35, "glide ratio {glide} (slur_ms {})", fitted.slur_ms);
        assert!(dip.abs() < 1.5, "dip off by {dip} dB (slur_dip {})", fitted.slur_dip);
    }
}
