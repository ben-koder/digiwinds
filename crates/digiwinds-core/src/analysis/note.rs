//! Per-note analysis: segment a recording into notes, track pitch (YIN), and measure the
//! steady spectrum as harmonic amplitudes plus the noise between them.
//!
//! Works the same on recordings (Iowa MIS scales, EWI line-out captures) and on our own
//! renders, so the two can be compared number for number.

const FRAME_S: f32 = 0.01;
const MERGE_GAP_S: f32 = 0.08;
const MIN_NOTE_S: f32 = 0.25;
const YIN_THRESHOLD: f32 = 0.12;
const MIN_HZ: f32 = 50.0;
const MAX_F0_HZ: f32 = 2500.0;
const MAX_NOISE_TO_TONE_DB: f32 = -6.0;
const MAX_BELOW_MEDIAN_DB: f32 = 25.0;
const GAP_MARGIN_S: f32 = 0.15;
const MIN_GAP_S: f32 = 0.2;

/// Steady-state spectrum of one note.
#[derive(Debug, Clone, PartialEq)]
pub struct Spectrum {
    pub f0: f32,
    /// Linear amplitude of harmonic k+1.
    pub harmonics: Vec<f32>,
    /// Noise power between the harmonics, up to the analysis limit.
    pub noise_power: f32,
    /// RMS of the analysed segment, dBFS.
    pub level_db: f32,
    /// See [`noise_swing_db`]; `None` where nobody asked.
    pub noise_swing_db: Option<f32>,
}

impl Spectrum {
    pub fn harmonic_power(&self) -> f32 {
        self.harmonics.iter().map(|a| a * a * 0.5).sum()
    }

    pub fn noise_to_tone_db(&self) -> f32 {
        10.0 * (self.noise_power.max(1e-20) / self.harmonic_power().max(1e-20)).log10()
    }

    /// Amplitude-weighted mean harmonic number.
    pub fn centroid(&self) -> f32 {
        let total: f32 = self.harmonics.iter().sum();
        let weighted: f32 = self.harmonics.iter().enumerate().map(|(k, a)| (k + 1) as f32 * a).sum();
        if total > 0.0 {
            weighted / total
        } else {
            0.0
        }
    }

    /// Harmonic k (1-based) in dB relative to the total harmonic power.
    pub fn relative_db(&self, k: usize) -> f32 {
        let a = self.harmonics.get(k - 1).copied().unwrap_or(0.0);
        10.0 * ((a * a * 0.5).max(1e-20) / self.harmonic_power().max(1e-20)).log10()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    /// Sample range of the sounding note.
    pub start: usize,
    pub end: usize,
    /// Exact MIDI pitch from the measured f0.
    pub pitch: f32,
    pub spectrum: Spectrum,
    /// 10 % → 90 % rise time of the RMS envelope.
    pub attack_ms: f32,
    /// Background noise (from the gaps) relative to the tone; already subtracted from `spectrum.noise_power`.
    pub background_to_tone_db: f32,
}

impl Note {
    pub fn midi(&self) -> u8 {
        self.pitch.round().clamp(0.0, 127.0) as u8
    }

    pub fn cents(&self) -> f32 {
        (self.pitch - self.pitch.round()) * 100.0
    }
}

/// Split a recording into notes separated by silence, and analyse each one.
/// Key clicks and breaths (noise above the tone, or far below the typical note) are dropped.
/// Background noise measured in the gaps is subtracted, so mic and room hiss is not taken for breath.
pub fn analyze_notes(samples: &[f32], sr: f32, max_hz: f32) -> Vec<Note> {
    let regions = segment(samples, sr);
    let gaps = gaps(&regions, samples.len(), sr);
    let notes: Vec<Note> = regions
        .iter()
        .filter_map(|&(start, end)| {
            let mut note = analyze_note(samples, sr, start, end, max_hz)?;
            let background = background_noise(samples, &gaps, sr, note.spectrum.f0, max_hz);
            note.background_to_tone_db =
                10.0 * (background.max(1e-20) / note.spectrum.harmonic_power().max(1e-20)).log10();
            note.spectrum.noise_power = (note.spectrum.noise_power - background).max(0.1 * note.spectrum.noise_power);
            Some(note)
        })
        .collect();
    let mut levels: Vec<f32> = notes.iter().map(|n| n.spectrum.level_db).collect();
    levels.sort_by(f32::total_cmp);
    let median = levels.get(levels.len() / 2).copied().unwrap_or(0.0);
    notes
        .into_iter()
        .filter(|n| {
            n.spectrum.noise_to_tone_db() < MAX_NOISE_TO_TONE_DB && n.spectrum.level_db > median - MAX_BELOW_MEDIAN_DB
        })
        .collect()
}

/// Sounding regions by frame RMS: above both the noise floor + 15 dB and the peak − 50 dB.
pub fn segment(samples: &[f32], sr: f32) -> Vec<(usize, usize)> {
    let frame = ((sr * FRAME_S) as usize).max(1);
    let db: Vec<f32> = samples.chunks(frame).map(|c| to_db(rms(c))).collect();
    if db.is_empty() {
        return Vec::new();
    }
    let mut sorted = db.clone();
    sorted.sort_by(f32::total_cmp);
    let floor = sorted[sorted.len() / 10];
    let peak = sorted[sorted.len() - 1];
    // Files with little silence put the 10th percentile in a release tail; notes are within 25 dB of the peak.
    let threshold = (floor + 15.0).max(peak - 50.0).min(peak - 25.0);

    let mut regions: Vec<(usize, usize)> = Vec::new();
    let mut open = None;
    for (i, &d) in db.iter().enumerate() {
        match (d > threshold, open) {
            (true, None) => open = Some(i),
            (false, Some(s)) => {
                regions.push((s, i));
                open = None;
            }
            _ => {}
        }
    }
    if let Some(s) = open {
        regions.push((s, db.len()));
    }
    let gap = (MERGE_GAP_S / FRAME_S) as usize;
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for r in regions {
        match merged.last_mut() {
            Some(last) if r.0 - last.1 <= gap => last.1 = r.1,
            _ => merged.push(r),
        }
    }
    let min = (MIN_NOTE_S / FRAME_S) as usize;
    merged.into_iter().filter(|(s, e)| e - s >= min).map(|(s, e)| (s * frame, (e * frame).min(samples.len()))).collect()
}

/// Silent stretches between notes, trimmed away from note edges (tails, breaths).
fn gaps(regions: &[(usize, usize)], len: usize, sr: f32) -> Vec<(usize, usize)> {
    let margin = (GAP_MARGIN_S * sr) as usize;
    let mut out = Vec::new();
    let mut from = 0;
    for &(start, end) in regions.iter().chain(std::iter::once(&(len, len))) {
        let (a, b) = (from + margin, start.saturating_sub(margin));
        if b > a + (MIN_GAP_S * sr) as usize {
            out.push((a, b));
        }
        from = end;
    }
    out
}

/// Noise power between harmonics of `f0` in the silent gaps, frame-weighted mean.
fn background_noise(samples: &[f32], gaps: &[(usize, usize)], sr: f32, f0: f32, max_hz: f32) -> f32 {
    let (mut sum, mut weight) = (0.0, 0.0);
    for &(a, b) in gaps {
        let w = (b - a) as f32;
        sum += measure(&samples[a..b], sr, f0, max_hz).noise_power * w;
        weight += w;
    }
    if weight > 0.0 {
        sum / weight
    } else {
        0.0
    }
}

/// Steady part: skip the attack and the release.
pub fn steady_range(start: usize, end: usize, sr: f32) -> (usize, usize) {
    let len = end - start;
    let head = ((0.2 * sr) as usize).max(len / 4);
    let tail = ((0.15 * sr) as usize).max(len / 5);
    if head + tail + (0.1 * sr) as usize > len {
        (start + len / 4, end - len / 4)
    } else {
        (start + head, end - tail)
    }
}

fn analyze_note(samples: &[f32], sr: f32, start: usize, end: usize, max_hz: f32) -> Option<Note> {
    let (s0, s1) = steady_range(start, end, sr);
    let steady = &samples[s0..s1];
    let window = &steady[steady.len().saturating_sub(8192) / 2..][..steady.len().min(8192)];
    let f0 = refine_f0(window, sr, yin(window, sr)?);
    let spectrum = Spectrum { noise_swing_db: noise_swing_db(steady, sr, f0), ..measure(steady, sr, f0, max_hz) };
    Some(Note {
        start,
        end,
        pitch: 69.0 + 12.0 * (f0 / 440.0).log2(),
        attack_ms: attack_ms(&samples[start..end], sr, rms(steady)),
        background_to_tone_db: f32::NEG_INFINITY,
        spectrum,
    })
}

/// YIN fundamental estimate (de Cheveigné & Kawahara 2002).
pub fn yin(x: &[f32], sr: f32) -> Option<f32> {
    let tau_min = (sr / MAX_F0_HZ) as usize;
    let tau_max = ((sr / MIN_HZ) as usize).min(x.len() / 2);
    if tau_max <= tau_min + 2 {
        return None;
    }
    let n = x.len() - tau_max;
    let mut d = vec![0.0f32; tau_max + 1];
    for (tau, dt) in d.iter_mut().enumerate().skip(1) {
        *dt = square_distance(&x[..n], &x[tau..tau + n]);
    }
    let mut running = 0.0;
    let mut cmnd = vec![1.0f32; tau_max + 1];
    for tau in 1..=tau_max {
        running += d[tau];
        cmnd[tau] = if running > 0.0 { d[tau] * tau as f32 / running } else { 1.0 };
    }
    let mut tau = tau_min;
    let best = loop {
        if tau >= tau_max {
            break (tau_min..tau_max).min_by(|&a, &b| cmnd[a].total_cmp(&cmnd[b]))?;
        }
        if cmnd[tau] < YIN_THRESHOLD {
            while tau + 1 < tau_max && cmnd[tau + 1] < cmnd[tau] {
                tau += 1;
            }
            break tau;
        }
        tau += 1;
    };
    let (a, b, c) = (cmnd[best - 1], cmnd[best], cmnd[(best + 1).min(tau_max)]);
    let shift = if a - 2.0 * b + c != 0.0 { 0.5 * (a - c) / (a - 2.0 * b + c) } else { 0.0 };
    Some(sr / (best as f32 + shift.clamp(-1.0, 1.0)))
}

/// Maximize the energy of the first harmonics within ±30 cents, in 1-cent steps.
fn refine_f0(x: &[f32], sr: f32, f0: f32) -> f32 {
    let window = hann(x.len());
    let energy = |f: f32| -> f32 {
        (1..=8).map(|k| k as f32 * f).take_while(|&h| h < sr * 0.45).map(|h| dft_power(x, &window, h / sr)).sum()
    };
    (-30..=30).map(|c| f0 * (c as f32 / 1200.0).exp2()).max_by(|a, b| energy(*a).total_cmp(&energy(*b))).unwrap_or(f0)
}

/// Hann-windowed DFT at the harmonics (amplitudes) and at the midpoints between them (noise).
pub fn measure(x: &[f32], sr: f32, f0: f32, max_hz: f32) -> Spectrum {
    let limit = max_hz.min(sr * 0.45);
    let count = ((limit / f0) as usize).max(1);
    let n = ((16.0 * sr / f0) as usize).clamp(2048, 16384).min(x.len());
    let window = hann(n);
    let sum_w: f32 = window.iter().sum();
    let sum_w2: f32 = window.iter().map(|w| w * w).sum();
    let hop = (n / 2).max(1);
    let mut power = vec![0.0f32; count];
    let mut noise = 0.0f32;
    let mut frames = 0;
    let mut pos = 0;
    // The harmonics, then the midpoints above them.
    let middles = (1..=count).filter(|&k| (k as f32 + 0.5) * f0 < limit).count();
    let at = |i: usize| if i < count { (i + 1) as f32 } else { (i - count) as f32 + 1.5 };
    let bins: Vec<f32> = (0..count + middles).map(|i| at(i) * f0 / sr).collect();
    let mut windowed = vec![0.0f32; n];
    while pos + n <= x.len() {
        for ((y, &v), &w) in windowed.iter_mut().zip(&x[pos..pos + n]).zip(&window) {
            *y = v * w;
        }
        for (i, found) in dft_powers(&windowed, &bins).into_iter().enumerate() {
            if i < count {
                power[i] += 4.0 * found / (sum_w * sum_w);
            } else {
                // Band of width f0 around the midpoint holds |X|²/Σw² · 2·f0/sr of white-noise power.
                noise += found / sum_w2 * 2.0 * f0 / sr;
            }
        }
        frames += 1;
        pos += hop;
    }
    let frames = frames.max(1) as f32;
    Spectrum {
        f0,
        harmonics: power.iter().map(|p| (p / frames).sqrt()).collect(),
        noise_power: noise / frames,
        level_db: to_db(rms(x)),
        noise_swing_db: None,
    }
}

/// How much the noise swells and ebbs within a period of the tone, in dB between the parts of the
/// period where it is strongest and weakest. Breath noise that a reed cuts off in every period swings
/// by 15 dB and more, and sounds like a coding artefact; that of a recorded clarinet by 2 to 6.
///
/// What a period does not share with the one before is taken for noise. Where a player's pitch wavers
/// some of the tone is too, so a loud, bright recording can seem to swing more than it does.
pub fn noise_swing_db(x: &[f32], sr: f32, f0: f32) -> Option<f32> {
    /// High enough to leave out the strong harmonics, low enough to interpolate well.
    const BAND_HZ: (f32, f32) = (3500.0, 10_000.0);
    const HALF_TAPS: isize = 32;
    const PARTS: usize = 8;
    /// Periods that are taken to be of one length.
    const STRETCH: f32 = 6.0;
    let period = sr / f0;
    let stretch = (STRETCH * period) as usize;
    let margin = (1.02 * period) as usize + 3;
    if period < PARTS as f32 || x.len() < 2 * stretch + margin {
        return None;
    }
    let sinc = |hz: f32, t: f32| {
        let w = 2.0 * hz / sr;
        if t == 0.0 {
            w
        } else {
            (std::f32::consts::PI * w * t).sin() / (std::f32::consts::PI * t)
        }
    };
    let taps: Vec<f32> = (-HALF_TAPS..=HALF_TAPS)
        .map(|i| {
            let t = i as f32;
            let window = 0.5 + 0.5 * (std::f32::consts::PI * t / (HALF_TAPS + 1) as f32).cos();
            window * (sinc(BAND_HZ.1.min(0.45 * sr), t) - sinc(BAND_HZ.0, t))
        })
        .collect();
    let band: Vec<f32> = x.windows(taps.len()).map(|w| w.iter().zip(&taps).map(|(a, b)| a * b).sum()).collect();
    // Between samples: a cubic through the four around it.
    let at = |n: usize, back: f32| {
        let i = n - back.ceil() as usize;
        let t = back.ceil() - back;
        let [a, b, c, d] = [band[i - 1], band[i], band[i + 1], band[i + 2]];
        b + 0.5 * t * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a)))
    };
    let mut power = [0.0f32; PARTS];
    let mut start = margin;
    while start + stretch + 2 < band.len() {
        let range = start..start + stretch;
        let left = |period: f32| range.clone().map(|n| (band[n] - at(n, period)).powi(2)).sum::<f32>();
        let length = (-4..=4)
            .map(|i| period * (1.0 + 0.001 * i as f32))
            .min_by(|a, b| left(*a).total_cmp(&left(*b)))
            .unwrap_or(period);
        // Where in its period the tone is, by its fundamental.
        let turn = |n: usize| std::f32::consts::TAU * (n - start) as f32 / length;
        let (s, c) = range.clone().fold((0.0, 0.0), |(s, c), n| {
            let (sin, cos) = turn(n).sin_cos();
            let v = x[n + HALF_TAPS as usize];
            (s + v * sin, c + v * cos)
        });
        let phase = s.atan2(c);
        for n in range.clone() {
            let part = ((turn(n) - phase) / std::f32::consts::TAU).rem_euclid(1.0) * PARTS as f32;
            power[(part as usize).min(PARTS - 1)] += (band[n] - at(n, length)).powi(2);
        }
        start += stretch;
    }
    let (most, least) = power.iter().fold((0.0f32, f32::MAX), |(m, l), &p| (m.max(p), l.min(p)));
    (least > 0.0).then(|| 10.0 * (most / least).log10())
}

fn attack_ms(note: &[f32], sr: f32, steady_rms: f32) -> f32 {
    let frame = ((sr * 0.005) as usize).max(1);
    let env: Vec<f32> = note.chunks(frame).map(rms).collect();
    let t10 = env.iter().position(|&r| r >= 0.1 * steady_rms);
    let t90 = env.iter().position(|&r| r >= 0.9 * steady_rms);
    match (t10, t90) {
        (Some(a), Some(b)) if b >= a => (b - a) as f32 * frame as f32 / sr * 1000.0,
        _ => f32::NAN,
    }
}

/// Σ(a−b)², summed in lanes so that the compiler can use vector instructions.
pub(crate) fn square_distance(a: &[f32], b: &[f32]) -> f32 {
    const LANES: usize = 16;
    let mut sums = [0.0f32; LANES];
    let (a, b) = (a.chunks_exact(LANES), b.chunks_exact(LANES));
    let rest: f32 = a.remainder().iter().zip(b.remainder()).map(|(a, b)| (a - b) * (a - b)).sum();
    for (a, b) in a.zip(b) {
        for i in 0..LANES {
            let d = a[i] - b[i];
            sums[i] += d * d;
        }
    }
    sums.iter().sum::<f32>() + rest
}

/// [`dft_power`] of an already windowed frame at many frequencies, eight at a time. The phasors
/// are set afresh for every block, so single precision is enough.
fn dft_powers(x: &[f32], frequencies: &[f32]) -> Vec<f32> {
    const LANES: usize = 8;
    const BLOCK: usize = 128;
    let mut out = Vec::with_capacity(frequencies.len());
    for group in frequencies.chunks(LANES) {
        let turns: [f64; LANES] = std::array::from_fn(|i| group.get(i).map_or(0.0, |&f| f64::from(f)));
        let step = turns.map(|t| (std::f64::consts::TAU * t).sin_cos());
        let (s, c) = (step.map(|v| v.0 as f32), step.map(|v| v.1 as f32));
        let (mut sum_re, mut sum_im) = ([0.0f64; LANES], [0.0f64; LANES]);
        for (b, block) in x.chunks(BLOCK).enumerate() {
            let phase = turns.map(|t| (std::f64::consts::TAU * (t * (b * BLOCK) as f64).fract()).sin_cos());
            let (mut im, mut re) = (phase.map(|v| v.0 as f32), phase.map(|v| v.1 as f32));
            let (mut acc_re, mut acc_im) = ([0.0f32; LANES], [0.0f32; LANES]);
            for &y in block {
                for i in 0..LANES {
                    acc_re[i] += y * re[i];
                    acc_im[i] += y * im[i];
                    (re[i], im[i]) = (re[i] * c[i] - im[i] * s[i], re[i] * s[i] + im[i] * c[i]);
                }
            }
            for i in 0..LANES {
                sum_re[i] += f64::from(acc_re[i]);
                sum_im[i] += f64::from(acc_im[i]);
            }
        }
        out.extend((0..group.len()).map(|i| (sum_re[i] * sum_re[i] + sum_im[i] * sum_im[i]) as f32));
    }
    out
}

/// |X(f)|² of a windowed frame at normalized frequency `f` (cycles per sample).
pub(crate) fn dft_power(x: &[f32], window: &[f32], f: f32) -> f32 {
    let (s, c) = (std::f64::consts::TAU * f as f64).sin_cos();
    let (mut re, mut im) = (1.0f64, 0.0f64);
    let (mut acc_re, mut acc_im) = (0.0f64, 0.0f64);
    for (i, (&v, &w)) in x.iter().zip(window).enumerate() {
        let y = (v * w) as f64;
        acc_re += y * re;
        acc_im -= y * im;
        (re, im) = (re * c - im * s, re * s + im * c);
        if i % 1024 == 1023 {
            let norm = (re * re + im * im).sqrt();
            re /= norm;
            im /= norm;
        }
    }
    (acc_re * acc_re + acc_im * acc_im) as f32
}

pub(crate) fn hann(n: usize) -> Vec<f32> {
    (0..n).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos()).collect()
}

pub fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|s| s * s).sum::<f32>() / x.len().max(1) as f32).sqrt()
}

pub fn to_db(x: f32) -> f32 {
    20.0 * x.max(1e-10).log10()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 44_100.0;

    fn tone(f0: f32, amps: &[f32], noise: f32, seconds: f32) -> Vec<f32> {
        let mut rng = 1u32;
        (0..(seconds * SR) as usize)
            .map(|i| {
                rng ^= rng << 13;
                rng ^= rng >> 17;
                rng ^= rng << 5;
                let white = (rng as f32 / u32::MAX as f32) * 2.0 - 1.0;
                let t = i as f32 / SR;
                amps.iter()
                    .enumerate()
                    .map(|(k, a)| a * (std::f32::consts::TAU * (k + 1) as f32 * f0 * t).sin())
                    .sum::<f32>()
                    + white * noise
            })
            .collect()
    }

    #[test]
    fn yin_finds_pitch_of_a_rich_tone_without_octave_errors() {
        for f0 in [110.0, 233.1, 440.0, 1046.5] {
            let x = tone(f0, &[0.3, 0.6, 0.4, 0.3, 0.2], 0.0, 0.2);
            let est = refine_f0(&x[..8192], SR, yin(&x[..8192], SR).unwrap());
            let cents = 1200.0 * (est / f0).log2();
            assert!(cents.abs() < 2.0, "{f0} Hz read as {est} ({cents:+.1} cents)");
        }
    }

    #[test]
    fn measure_recovers_harmonics_and_noise() {
        let amps = [0.5, 0.25, 0.1, 0.05];
        let x = tone(220.0, &amps, 0.05, 1.0);
        let s = measure(&x, SR, 220.0, 10_000.0);
        for (k, a) in amps.iter().enumerate() {
            let err = to_db(s.harmonics[k] / a);
            assert!(err.abs() < 0.5, "H{} off by {err:.2} dB", k + 1);
        }
        // Uniform white noise of amplitude 0.05 has power 0.05²/3; 10 kHz of 22.05 kHz is in band.
        let expected = 0.05f32.powi(2) / 3.0 * (10_000.0 - 330.0) / (SR / 2.0);
        let err = 10.0 * (s.noise_power / expected).log10();
        assert!(err.abs() < 1.0, "noise power off by {err:.2} dB");
    }

    #[test]
    fn many_frequencies_at_once_give_the_same_as_one_by_one() {
        let x = tone(97.0, &[0.5, 0.25, 0.1, 0.0003], 0.0001, 0.4);
        let x = &x[..16_384];
        let window = hann(x.len());
        let windowed: Vec<f32> = x.iter().zip(&window).map(|(x, w)| x * w).collect();
        let bins: Vec<f32> = (1..60).map(|k| k as f32 * 48.5 / SR).collect();
        let slow: Vec<f32> = bins.iter().map(|&f| dft_power(x, &window, f)).collect();
        // Single precision rounds 120 dB below the loudest partial.
        let rounding = 1e-12 * slow.iter().fold(0.0f32, |m, p| m.max(*p));
        for ((f, fast), slow) in bins.iter().zip(dft_powers(&windowed, &bins)).zip(slow) {
            assert!((fast - slow).abs() < 1e-3 * slow + rounding, "{f}: {fast} for {slow}");
        }
        let far = square_distance(&x[..1003], &x[7..1010]);
        let near: f32 = (0..1003).map(|i| (x[i] - x[i + 7]).powi(2)).sum();
        assert!((far / near - 1.0).abs() < 1e-4);
    }

    #[test]
    fn segments_a_scale_into_notes() {
        let mut x = vec![0.0; (0.5 * SR) as usize];
        for (i, f0) in [220.0, 246.9, 261.6].iter().enumerate() {
            x.extend(tone(*f0, &[0.2 / (i + 1) as f32, 0.1], 0.0, 1.0));
            x.extend(tone(1.0, &[0.0], 0.0005, 0.6));
        }
        let notes = analyze_notes(&x, SR, 8000.0);
        let midi: Vec<u8> = notes.iter().map(Note::midi).collect();
        assert_eq!(midi, vec![57, 59, 60]);
        assert!(notes.iter().all(|n| n.cents().abs() < 3.0));
    }

    /// A tone with noise that goes on all the time, and with noise that a reed lets through half the time.
    #[test]
    fn noise_that_a_reed_chops_is_told_from_steady_noise() {
        let swing = |hz: f32, chopped: bool| {
            let mut seed = 1u32;
            let x: Vec<f32> = (0..24_000)
                .map(|i| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let noise = seed as f32 / u32::MAX as f32 - 0.5;
                    let turn = std::f32::consts::TAU * hz * i as f32 / SR;
                    let tone: f32 = (1..30).map(|k| (k as f32 * turn).sin() / (k * k) as f32).sum();
                    let open = if chopped && turn.sin() < 0.0 { 0.1 } else { 1.0 };
                    0.2 * tone + 0.01 * open * noise
                })
                .collect();
            noise_swing_db(&x, SR, 1.001 * hz).unwrap()
        };
        for hz in [150.0, 331.3, 880.0] {
            let (steady, chopped) = (swing(hz, false), swing(hz, true));
            assert!(steady < 3.0 && chopped > 12.0, "{hz} Hz: {steady:.1} and {chopped:.1} dB");
        }
    }
}
