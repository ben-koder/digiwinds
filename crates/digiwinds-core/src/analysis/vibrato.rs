//! Vibrato: how loudness and brightness move with the pitch of a sustained note.
//!
//! On the EWI, bite vibrato arrives only as pitch bend. Real instruments modulate level and
//! spectrum with it (a flute's vibrato is largely amplitude; formants turn pitch motion into
//! level motion). Per note: pitch, level (dB) and brightness (log amplitude-weighted harmonic
//! number) are tracked, the vibrato rate is found in 3–9 Hz, and each series is projected onto
//! that frequency. The in-phase transfer (dB and brightness per 100 cents) is what an
//! instantaneous coupling can reproduce; the phase is reported to show how well that holds.

use super::fit::best_breath;
use super::note::{analyze_notes, dft_power, hann, steady_range, to_db, Note};
use super::phrase::pitch_track;
use super::transient::median;
use crate::instrument::{Profile, SpectralInstrument};
use crate::synth::midi_hz;
use crate::Instrument;

const RATE_LO_HZ: f32 = 3.0;
const RATE_HI_HZ: f32 = 9.0;
const RATE_STEP_HZ: f32 = 0.05;
/// Below this peak extent the note has no vibrato worth measuring.
const MIN_EXTENT_CENTS: f32 = 5.0;
const HARMONICS: usize = 8;
const MODEL_SR: f32 = 48_000.0;
const MODEL_NOTE_S: f32 = 2.5;
const CC_S: f32 = 0.005;
/// Dynamics with fewer notes do not vote on the sign of a coupling.
const MIN_GROUP: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vibrato {
    pub rate_hz: f32,
    /// Peak pitch deviation.
    pub extent_cents: f32,
    /// Peak level deviation.
    pub level_db: f32,
    /// In-phase level change per 100 cents of vibrato (+ = louder when sharp).
    pub level_per_semitone: f32,
    /// Level phase relative to pitch, degrees (0 = in phase, ±180 = opposite).
    pub level_phase_deg: f32,
    /// In-phase brightness change (log2 of the centroid) per 100 cents.
    pub bright_per_semitone: f32,
    pub bright_phase_deg: f32,
}

/// Pitch (cents from `base`), level (dB), and brightness (log2 of the harmonic centroid) over
/// `x[range]`, with harmonics measured at the tracked pitch so pitch motion does not leak in.
pub(crate) fn series(x: &[f32], sr: f32, range: (usize, usize), base: f32) -> Option<(Vec<[f32; 3]>, f32)> {
    let seg = &x[range.0..range.1];
    let (track, hop_s) = pitch_track(seg, sr);
    let out: Vec<[f32; 3]> = track
        .iter()
        .filter(|f| f.pitch.is_finite() && (f.pitch - base).abs() < 1.0)
        .map(|f| {
            let f0 = midi_hz(f.pitch);
            let n = ((4.0 * sr / f0) as usize).clamp(128, 4096);
            let window = hann(n);
            let start = f.center.saturating_sub(n / 2).min(seg.len().saturating_sub(n));
            let frame = &seg[start..start + n.min(seg.len())];
            let amps: Vec<f32> = (1..=HARMONICS)
                .map(|k| k as f32 * f0)
                .take_while(|h| *h < sr * 0.45)
                .map(|h| dft_power(frame, &window[..frame.len()], h / sr).sqrt())
                .collect();
            let total: f32 = amps.iter().sum();
            let centroid = amps.iter().enumerate().map(|(k, a)| (k + 1) as f32 * a).sum::<f32>() / total.max(1e-12);
            [(f.pitch - base) * 100.0, to_db(f.rms), centroid.max(1e-3).log2()]
        })
        .collect();
    (out.len() > (1.0 / hop_s) as usize).then_some((out, hop_s))
}

/// Complex amplitude of `y` at `hz` (Hann-weighted, linear trend removed), peak units.
fn project(y: &[f32], hop_s: f32, hz: f32) -> (f32, f32) {
    let n = y.len() as f32;
    let mean_t = (n - 1.0) / 2.0;
    let mean_y = y.iter().sum::<f32>() / n;
    let (sxy, sxx) = y.iter().enumerate().fold((0.0, 0.0), |(a, b), (i, v)| {
        let t = i as f32 - mean_t;
        (a + t * (v - mean_y), b + t * t)
    });
    let slope = if sxx > 0.0 { sxy / sxx } else { 0.0 };
    let (mut re, mut im, mut sw) = (0.0, 0.0, 0.0);
    for (i, v) in y.iter().enumerate() {
        let w = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / (n - 1.0)).cos();
        let d = v - mean_y - slope * (i as f32 - mean_t);
        let ph = std::f32::consts::TAU * hz * i as f32 * hop_s;
        re += w * d * ph.cos();
        im -= w * d * ph.sin();
        sw += w;
    }
    (2.0 * re / sw, 2.0 * im / sw)
}

pub fn analyze_vibrato(x: &[f32], sr: f32, note: &Note) -> Option<Vibrato> {
    let (s, hop_s) = series(x, sr, steady_range(note.start, note.end, sr), note.pitch)?;
    let col = |c: usize| s.iter().map(|v| v[c]).collect::<Vec<f32>>();
    let (pitch, level, bright) = (col(0), col(1), col(2));
    let magnitude = |(re, im): (f32, f32)| (re * re + im * im).sqrt();
    let steps = ((RATE_HI_HZ - RATE_LO_HZ) / RATE_STEP_HZ) as usize;
    let rate = (0..=steps)
        .map(|i| RATE_LO_HZ + i as f32 * RATE_STEP_HZ)
        .max_by(|a, b| magnitude(project(&pitch, hop_s, *a)).total_cmp(&magnitude(project(&pitch, hop_s, *b))))?;
    let p = project(&pitch, hop_s, rate);
    let extent = magnitude(p);
    if extent < MIN_EXTENT_CENTS {
        return None;
    }
    // Transfer H = Y / P: real part is the in-phase coupling, angle the phase lag.
    let transfer = |y: (f32, f32)| {
        let den = p.0 * p.0 + p.1 * p.1;
        let (re, im) = ((y.0 * p.0 + y.1 * p.1) / den, (y.1 * p.0 - y.0 * p.1) / den);
        (re * 100.0, im.atan2(re).to_degrees())
    };
    let l = project(&level, hop_s, rate);
    let b = project(&bright, hop_s, rate);
    let (level_per_semitone, level_phase_deg) = transfer(l);
    let (bright_per_semitone, bright_phase_deg) = transfer(b);
    Some(Vibrato {
        rate_hz: rate,
        extent_cents: extent,
        level_db: magnitude(l),
        level_per_semitone,
        level_phase_deg,
        bright_per_semitone,
        bright_phase_deg,
    })
}

/// The model with a sinusoidal bite vibrato (pitch bend every 5 ms), measured like a recording.
pub fn model_vibrato(profile: &Profile, note: u8, breath: u8, rate_hz: f32, extent_cents: f32) -> Option<Vibrato> {
    let mut inst = SpectralInstrument::new(MODEL_SR, profile);
    let step = (CC_S * MODEL_SR) as usize;
    let mut out = vec![0.0; step * 10];
    inst.render(&mut out);
    inst.midi(0xb0, 2, breath);
    inst.midi(0x90, note, 100);
    let mut block = vec![0.0; step];
    let mut t = 0.0;
    while t < MODEL_NOTE_S {
        let cents = extent_cents * (std::f32::consts::TAU * rate_hz * t).sin();
        let bend = (8192.0 + cents / (profile.bend_range * 100.0) * 8192.0).round().clamp(0.0, 16383.0) as u16;
        inst.midi(0xe0, (bend & 0x7f) as u8, (bend >> 7) as u8);
        inst.render(&mut block);
        out.extend_from_slice(&block);
        t += CC_S;
    }
    inst.midi(0x80, note, 0);
    let mut tail = vec![0.0; (0.3 * MODEL_SR) as usize];
    inst.render(&mut tail);
    out.extend_from_slice(&tail);
    let n = analyze_notes(&out, MODEL_SR, 8000.0).into_iter().max_by_key(|n| n.end - n.start)?;
    analyze_vibrato(&out, MODEL_SR, &n)
}

#[derive(Debug, Clone, Copy)]
pub struct VibratoPair {
    pub rec: Vibrato,
    pub model: Vibrato,
}

/// Couplings are fitted to extent²-weighted in-phase transfers, stepping by the model's measured
/// response (secant: drive also moves brightness and brassiness, so the gain is not 1). A coupling
/// is only fitted when every dynamic agrees on its sign; otherwise the recording shows none.
pub fn fit_vibrato(
    start: &Profile,
    recs: &[(&'static str, Note, Vibrato)],
    iterations: usize,
) -> (Profile, Vec<VibratoPair>, Vec<VibratoPair>) {
    let evaluate = |p: &Profile| -> Vec<VibratoPair> {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        std::thread::scope(|scope| {
            let handles: Vec<_> = recs
                .chunks(recs.len().div_ceil(threads).max(1))
                .map(|part| {
                    scope.spawn(move || {
                        part.iter()
                            .filter_map(|(_, note, v)| {
                                let breath = best_breath(p, note.midi(), &note.spectrum, 8000.0).round() as u8;
                                model_vibrato(p, note.midi(), breath, v.rate_hz, v.extent_cents)
                                    .map(|m| VibratoPair { rec: *v, model: m })
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
        })
    };
    let weighted = |pairs: &[VibratoPair], f: &dyn Fn(&VibratoPair) -> f32| {
        let (sum, weight) = pairs.iter().fold((0.0, 0.0), |(s, w), q| {
            let e = q.rec.extent_cents * q.rec.extent_cents;
            (s + e * f(q), w + e)
        });
        if weight > 0.0 {
            sum / weight
        } else {
            f32::NAN
        }
    };
    let consistent = |f: fn(&Vibrato) -> f32| {
        let signs: Vec<f32> = ["pp", "p", "mp", "mf", "f", "ff"]
            .iter()
            .filter(|d| recs.iter().filter(|(dy, _, _)| dy == *d).count() >= MIN_GROUP)
            .map(|d| median(recs.iter().filter(|(dy, _, _)| dy == d).map(|(_, _, v)| f(v))))
            .filter(|m| m.is_finite())
            .collect();
        signs.iter().all(|m| *m > 0.0) || signs.iter().all(|m| *m < 0.0)
    };
    let fit_level = consistent(|v| v.level_per_semitone);
    let fit_bright = consistent(|v| v.bright_per_semitone);

    let before = evaluate(start);
    let mut p = *start;
    let mut pairs = before.clone();
    let mut last: Option<(f32, f32, f32, f32)> = None;
    for _ in 0..iterations {
        let target =
            (weighted(&pairs, &|q| q.rec.level_per_semitone), weighted(&pairs, &|q| q.rec.bright_per_semitone));
        let model =
            (weighted(&pairs, &|q| q.model.level_per_semitone), weighted(&pairs, &|q| q.model.bright_per_semitone));
        let gain = |dp: f32, dm: f32, default: f32| if dp.abs() > 1e-3 { (dm / dp).clamp(0.3, 5.0) } else { default };
        let (gl, gb) = match last {
            Some((pl, pb, ml, mb)) => {
                (gain(p.vibrato_level_db - pl, model.0 - ml, 1.0), gain(p.vibrato_bright - pb, model.1 - mb, 1.0))
            }
            None => (1.0, 1.0),
        };
        last = Some((p.vibrato_level_db, p.vibrato_bright, model.0, model.1));
        if fit_level && target.0.is_finite() && model.0.is_finite() {
            p.vibrato_level_db = (p.vibrato_level_db + 0.8 * (target.0 - model.0) / gl).clamp(-40.0, 40.0);
        }
        if fit_bright && target.1.is_finite() && model.1.is_finite() {
            p.vibrato_bright = (p.vibrato_bright + 0.8 * (target.1 - model.1) / gb).clamp(-3.0, 3.0);
        }
        pairs = evaluate(&p);
    }
    (p, before, pairs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::compare::anechoic;
    use crate::instrument::{ALTO_SAX, FLUTE};

    const SR: f32 = 44_100.0;

    /// 5.5 Hz vibrato, ±25 cents, level +2 dB when sharp, second harmonic steady.
    fn vibrato_tone() -> Vec<f32> {
        let mut x = vec![0.0; (0.3 * SR) as usize];
        let mut phase = 0.0f32;
        for i in 0..(2.5 * SR) as usize {
            let t = i as f32 / SR;
            let v = (std::f32::consts::TAU * 5.5 * t).sin();
            phase += 440.0 * (25.0 * v / 1200.0).exp2() / SR;
            let gain = 0.2 * 10f32.powf(2.0 * v / 20.0);
            x.push(gain * ((std::f32::consts::TAU * phase).sin() + 0.5 * (2.0 * std::f32::consts::TAU * phase).sin()));
        }
        x.extend(vec![0.0; (0.3 * SR) as usize]);
        x
    }

    #[test]
    fn measures_rate_extent_and_in_phase_level_coupling() {
        let x = vibrato_tone();
        let note = analyze_notes(&x, SR, 8000.0).remove(0);
        let v = analyze_vibrato(&x, SR, &note).unwrap();
        assert!((v.rate_hz - 5.5).abs() < 0.2, "{v:?}");
        assert!((v.extent_cents - 25.0).abs() < 5.0, "{v:?}");
        assert!((v.level_db - 2.0).abs() < 0.6, "{v:?}");
        assert!((v.level_per_semitone - 8.0).abs() < 2.5, "{v:?}");
        assert!(v.level_phase_deg.abs() < 30.0, "{v:?}");
    }

    #[test]
    fn model_level_coupling_is_linear_in_the_parameter() {
        // Gain is not 1 (drive also moves brightness and brassiness); the fitter steps by the slope.
        let base = Profile { vibrato_level_db: 0.0, ..anechoic(&ALTO_SAX) };
        let measure = |c: f32| {
            model_vibrato(&Profile { vibrato_level_db: c, ..base }, 62, 85, 5.5, 25.0).unwrap().level_per_semitone
        };
        let (a, b, c) = (measure(0.0), measure(5.0), measure(10.0));
        let (first, second) = (b - a, c - b);
        assert!(first > 3.0, "coupling had little effect: {first} dB/semitone");
        assert!((second / first - 1.0).abs() < 0.25, "not linear: {first} then {second}");
    }

    #[test]
    fn fit_vibrato_recovers_level_coupling() {
        let truth = Profile { vibrato_level_db: -12.0, ..anechoic(&FLUTE) };
        let recs: Vec<(&'static str, Note, Vibrato)> = [72u8, 76, 79]
            .iter()
            .filter_map(|&n| {
                let v = model_vibrato(&truth, n, 90, 5.0, 20.0)?;
                let spectrum = crate::analysis::compare::model_spectrum(&truth, n, 90, 8000.0);
                let note =
                    Note { start: 0, end: 0, pitch: n as f32, spectrum, attack_ms: 0.0, background_to_tone_db: 0.0 };
                Some(("mf", note, v))
            })
            .collect();
        assert_eq!(recs.len(), 3);
        let (fitted, _, _) = fit_vibrato(&anechoic(&FLUTE), &recs, 4);
        assert!((fitted.vibrato_level_db + 12.0).abs() < 3.0, "vibrato_level_db {}", fitted.vibrato_level_db);
    }
}
