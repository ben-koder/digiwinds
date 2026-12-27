//! Expression on sustained notes: micro-drift and breath–pitch coupling.
//!
//! Drift: pitch (cents) and level (dB) spread around a 0.5 s moving average over the steady part
//! of non-vibrato notes. The model's own spread at zero jitter (estimator noise, breath
//! noise) is a floor, so jitter is fitted on the variance above it.
//!
//! Crescendo: along a long crescendo–decrescendo note, the slope of pitch (cents per dB) and of
//! brightness (log2 centroid per dB) against level. Flutes sharpen with breath; the brightness
//! slope checks the power law on a continuum instead of at pp/mf/ff.

use super::fit::best_breath;
use super::note::{analyze_notes, steady_range, Note};
use super::transient::median;
use super::vibrato::series;
use crate::instrument::{Profile, SpectralInstrument};
use crate::Instrument;

const MODEL_SR: f32 = 48_000.0;
const DRIFT_NOTE_S: f32 = 2.5;
/// Moving-average window that separates fluctuation from phrasing.
const DRIFT_WINDOW_S: f32 = 0.5;
const CC_S: f32 = 0.005;
/// Only the top of a crescendo is used: the quiet ends are dominated by noise and room.
const CRESCENDO_SPAN_DB: f32 = 24.0;
const MIN_CRESCENDO_DB: f32 = 10.0;
const CRESCENDO_S: f32 = 3.0;
const CRESCENDO_BREATH: (f32, f32) = (12.0, 124.0);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drift {
    /// Standard deviation around a 0.5 s moving average.
    pub pitch_cents: f32,
    pub level_db: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Crescendo {
    /// Level range used for the slopes.
    pub span_db: f32,
    pub cents_per_db: f32,
    pub bright_per_db: f32,
}

/// Spread around a moving average, so swells and decays (phrasing) are not counted as drift.
fn fluctuation_std(y: &[f32], hop_s: f32) -> f32 {
    let half = ((DRIFT_WINDOW_S / hop_s) as usize / 2).max(1);
    if y.len() <= 2 * half {
        return f32::NAN;
    }
    let mut prefix = vec![0.0f64; y.len() + 1];
    for (i, v) in y.iter().enumerate() {
        prefix[i + 1] = prefix[i] + *v as f64;
    }
    let inner = half..y.len() - half;
    let n = inner.len() as f64;
    let var = inner
        .map(|i| {
            let mean = (prefix[i + half + 1] - prefix[i - half]) / (2 * half + 1) as f64;
            (y[i] as f64 - mean).powi(2)
        })
        .sum::<f64>()
        / n;
    var.sqrt() as f32
}

pub fn analyze_drift(x: &[f32], sr: f32, note: &Note) -> Option<Drift> {
    let (s, hop_s) = series(x, sr, steady_range(note.start, note.end, sr), note.pitch)?;
    let pitch: Vec<f32> = s.iter().map(|v| v[0]).collect();
    let level: Vec<f32> = s.iter().map(|v| v[1]).collect();
    let d = Drift { pitch_cents: fluctuation_std(&pitch, hop_s), level_db: fluctuation_std(&level, hop_s) };
    (d.pitch_cents.is_finite() && d.level_db.is_finite()).then_some(d)
}

/// Least-squares slope of `y` on `x`.
fn slope(x: &[f32], y: &[f32]) -> f32 {
    let n = x.len() as f32;
    let (mx, my) = (x.iter().sum::<f32>() / n, y.iter().sum::<f32>() / n);
    let (sxy, sxx) =
        x.iter().zip(y).fold((0.0, 0.0), |(a, b), (xi, yi)| (a + (xi - mx) * (yi - my), b + (xi - mx).powi(2)));
    if sxx > 0.0 {
        sxy / sxx
    } else {
        f32::NAN
    }
}

/// Slopes over the loudest `span_db` of the note (`None` = the default span).
pub fn analyze_crescendo(x: &[f32], sr: f32, note: &Note, span_db: Option<f32>) -> Option<Crescendo> {
    let (s, _) = series(x, sr, (note.start, note.end), note.pitch)?;
    let top = s.iter().map(|v| v[1]).fold(f32::NEG_INFINITY, f32::max);
    let span = span_db.unwrap_or(CRESCENDO_SPAN_DB);
    let used: Vec<&[f32; 3]> = s.iter().filter(|v| v[1] > top - span).collect();
    let level: Vec<f32> = used.iter().map(|v| v[1]).collect();
    let lo = level.iter().copied().fold(f32::INFINITY, f32::min);
    if top - lo < MIN_CRESCENDO_DB || used.len() < 50 {
        return None;
    }
    let pitch: Vec<f32> = used.iter().map(|v| v[0]).collect();
    let bright: Vec<f32> = used.iter().map(|v| v[2]).collect();
    Some(Crescendo { span_db: top - lo, cents_per_db: slope(&level, &pitch), bright_per_db: slope(&level, &bright) })
}

fn longest(buf: &[f32]) -> Option<Note> {
    analyze_notes(buf, MODEL_SR, 8000.0).into_iter().max_by_key(|n| n.end - n.start)
}

/// A steady model note at `breath`, measured like a recording.
pub fn model_drift(profile: &Profile, note: u8, breath: u8) -> Option<Drift> {
    let mut inst = SpectralInstrument::new(MODEL_SR, profile);
    let mut buf = vec![0.0; (0.05 * MODEL_SR) as usize];
    inst.render(&mut buf);
    inst.midi(0xb0, 2, breath);
    inst.midi(0x90, note, 100);
    let mut body = vec![0.0; (DRIFT_NOTE_S * MODEL_SR) as usize];
    inst.render(&mut body);
    buf.extend_from_slice(&body);
    inst.midi(0x80, note, 0);
    inst.midi(0xb0, 2, 0);
    let mut tail = vec![0.0; (0.3 * MODEL_SR) as usize];
    inst.render(&mut tail);
    buf.extend_from_slice(&tail);
    let n = longest(&buf)?;
    analyze_drift(&buf, MODEL_SR, &n)
}

/// The model through a breath crescendo and decrescendo (CC every 5 ms).
pub fn model_crescendo(profile: &Profile, note: u8, span_db: f32) -> Option<Crescendo> {
    let mut inst = SpectralInstrument::new(MODEL_SR, profile);
    let step = (CC_S * MODEL_SR) as usize;
    let mut buf = vec![0.0; step * 10];
    inst.render(&mut buf);
    let (lo, hi) = CRESCENDO_BREATH;
    inst.midi(0xb0, 2, lo as u8);
    inst.midi(0x90, note, 100);
    let mut block = vec![0.0; step];
    let mut t = 0.0;
    while t < 2.0 * CRESCENDO_S {
        let x = if t < CRESCENDO_S { t / CRESCENDO_S } else { 2.0 - t / CRESCENDO_S };
        inst.midi(0xb0, 2, (lo + (hi - lo) * x).round() as u8);
        inst.render(&mut block);
        buf.extend_from_slice(&block);
        t += CC_S;
    }
    inst.midi(0x80, note, 0);
    inst.midi(0xb0, 2, 0);
    let mut tail = vec![0.0; (0.3 * MODEL_SR) as usize];
    inst.render(&mut tail);
    buf.extend_from_slice(&tail);
    let n = longest(&buf)?;
    analyze_crescendo(&buf, MODEL_SR, &n, Some(span_db))
}

fn parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> Option<R> + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|scope| {
        let f = &f;
        let handles: Vec<_> = items
            .chunks(items.len().div_ceil(threads).max(1))
            .map(|part| scope.spawn(move || part.iter().filter_map(f).collect::<Vec<R>>()))
            .collect();
        handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    })
}

/// Jitter scaled so the model's spread above its zero-jitter floor matches the recordings'.
/// Returns the fitted profile and (recorded, floor, before, after) medians for pitch and level.
pub fn fit_drift(start: &Profile, recs: &[(Note, Drift)]) -> (Profile, [(f32, f32, f32, f32); 2]) {
    let measure = |p: &Profile| {
        let d = parallel(recs, |(note, _)| {
            let breath = best_breath(p, note.midi(), &note.spectrum, 8000.0).round() as u8;
            model_drift(p, note.midi(), breath)
        });
        (median(d.iter().map(|x| x.pitch_cents)), median(d.iter().map(|x| x.level_db)))
    };
    let rec = (median(recs.iter().map(|(_, d)| d.pitch_cents)), median(recs.iter().map(|(_, d)| d.level_db)));
    let floor = measure(&Profile { jitter_cents: 0.0, jitter_db: 0.0, ..*start });
    let before = measure(start);
    let scale = |rec: f32, floor: f32, now: f32| {
        let excess = now * now - floor * floor;
        if excess > 1e-6 {
            ((rec * rec - floor * floor).max(0.0) / excess).sqrt()
        } else {
            1.0
        }
    };
    let p = Profile {
        jitter_cents: (start.jitter_cents * scale(rec.0, floor.0, before.0)).clamp(0.0, 20.0),
        jitter_db: (start.jitter_db * scale(rec.1, floor.1, before.1)).clamp(0.0, 3.0),
        ..*start
    };
    let after = measure(&p);
    (p, [(rec.0, floor.0, before.0, after.0), (rec.1, floor.1, before.1, after.1)])
}

/// Breath–pitch coupling is linear in `breath_pitch_cents`: two probes give it in closed form.
/// Returns the fitted profile and (recorded, before, after) medians of cents per dB.
pub fn fit_crescendo(start: &Profile, recs: &[(Note, Crescendo)]) -> (Profile, (f32, f32, f32)) {
    let slope_at = |p: &Profile| {
        median(parallel(recs, |(note, c)| model_crescendo(p, note.midi(), c.span_db)).iter().map(|m| m.cents_per_db))
    };
    let rec = median(recs.iter().map(|(_, c)| c.cents_per_db));
    let before = slope_at(start);
    let s0 = slope_at(&Profile { breath_pitch_cents: 0.0, ..*start });
    let s1 = slope_at(&Profile { breath_pitch_cents: 30.0, ..*start });
    let k = (s1 - s0) / 30.0;
    let mut p = *start;
    if k.abs() > 1e-4 && rec.is_finite() {
        p.breath_pitch_cents = ((rec - s0) / k).clamp(-40.0, 60.0);
    }
    let after = slope_at(&p);
    (p, (rec, before, after))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::compare::anechoic;
    use crate::instrument::{CLARINET, FLUTE};

    #[test]
    fn model_drift_grows_with_jitter() {
        let p = Profile { room: 0.0, ..CLARINET };
        let still = model_drift(&Profile { jitter_cents: 0.0, jitter_db: 0.0, ..p }, 62, 90).unwrap();
        let moving = model_drift(&Profile { jitter_cents: 8.0, jitter_db: 1.0, ..p }, 62, 90).unwrap();
        assert!(moving.pitch_cents > still.pitch_cents + 2.0, "{still:?} → {moving:?}");
        assert!(moving.level_db > still.level_db + 0.2, "{still:?} → {moving:?}");
    }

    #[test]
    fn crescendo_shows_breath_pitch_and_brightening() {
        let quiet = Profile { room: 0.0, jitter_cents: 0.0, jitter_db: 0.0, ..anechoic(&FLUTE) };
        let flat = model_crescendo(&Profile { breath_pitch_cents: 0.0, ..quiet }, 72, 20.0).unwrap();
        let sharp = model_crescendo(&Profile { breath_pitch_cents: 30.0, ..quiet }, 72, 20.0).unwrap();
        assert!(flat.cents_per_db.abs() < 0.3, "{flat:?}");
        assert!(sharp.cents_per_db > 0.5, "{sharp:?}");
        assert!(flat.bright_per_db > 0.0, "louder should be brighter: {flat:?}");
    }

    #[test]
    fn fit_crescendo_recovers_breath_pitch() {
        let quiet = Profile { room: 0.0, jitter_cents: 0.0, jitter_db: 0.0, ..anechoic(&FLUTE) };
        let truth = Profile { breath_pitch_cents: 20.0, ..quiet };
        let recs: Vec<(Note, Crescendo)> = [72u8, 79]
            .iter()
            .filter_map(|&n| {
                let c = model_crescendo(&truth, n, 20.0)?;
                let spectrum = crate::analysis::compare::model_spectrum(&truth, n, 90, 8000.0);
                Some((
                    Note { start: 0, end: 0, pitch: n as f32, spectrum, attack_ms: 0.0, background_to_tone_db: 0.0 },
                    c,
                ))
            })
            .collect();
        let (fitted, _) = fit_crescendo(&Profile { breath_pitch_cents: 0.0, ..quiet }, &recs);
        assert!((fitted.breath_pitch_cents - 20.0).abs() < 5.0, "breath_pitch_cents {}", fitted.breath_pitch_cents);
    }
}
