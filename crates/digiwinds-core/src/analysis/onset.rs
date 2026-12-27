//! Onset character: what makes an attack sound natural, harsh, or like a click.
//!
//! Per note, with the same code for recordings and for any engine:
//!
//! - `rise_ms`: 10 → 90 % of the steady RMS (2 ms windows).
//! - `overshoot_db`: peak level in the first 150 ms over the steady level (the accent).
//!   Low notes last longer than a window, so it also finds the crests of their waves.
//! - `surge_db`: the same over whole periods: what is heard as louder.
//! - `click_db`: peak high-band (> 5 kHz) level in the first 20 ms over the steady high band,
//!   2 ms windows. A tongue-release burst or a discontinuity shows here; a natural onset stays
//!   near 0 dB or below.
//! - `bright_db`: peak share of energy above 1.5 kHz during the first 80 ms over its steady
//!   share, 10 ms windows. Harshness: the onset is brighter than the note it becomes. Real
//!   attacks fill in from the bottom (Worman), so this is usually negative.

use super::note::{rms, steady_range, to_db, Note};
use crate::synth::midi_hz;
use crate::Instrument;

const ONSET_FRACTION: f32 = 0.1;
const SEARCH_BEFORE_S: f32 = 0.1;
const ENVELOPE_S: f32 = 0.002;
/// Shortest window of [`surge_db`].
const SURGE_S: f32 = 0.01;
const OVERSHOOT_S: f32 = 0.15;
const CLICK_S: f32 = 0.02;
const CLICK_HZ: f32 = 5000.0;
const BRIGHT_S: f32 = 0.08;
const BRIGHT_WINDOW_S: f32 = 0.01;
const BRIGHT_HZ: f32 = 1500.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Onset {
    pub rise_ms: f32,
    pub overshoot_db: f32,
    pub click_db: f32,
    pub bright_db: f32,
    /// Overshoot heard over whole periods ([`surge_db`]); `overshoot_db` also counts wave crests.
    pub surge_db: f32,
}

/// Second-order Butterworth high-pass (RBJ), applied to a whole buffer.
fn highpass(x: &[f32], sr: f32, hz: f32) -> Vec<f32> {
    let w = std::f32::consts::TAU * hz.min(0.45 * sr) / sr;
    let (s, c) = w.sin_cos();
    let alpha = s / std::f32::consts::SQRT_2;
    let a0 = 1.0 + alpha;
    let b = [(1.0 + c) / 2.0 / a0, -(1.0 + c) / a0, (1.0 + c) / 2.0 / a0];
    let a = [-2.0 * c / a0, (1.0 - alpha) / a0];
    let (mut x1, mut x2, mut y1, mut y2) = (0.0, 0.0, 0.0, 0.0);
    x.iter()
        .map(|&x0| {
            let y = b[0] * x0 + b[1] * x1 + b[2] * x2 - a[0] * y1 - a[1] * y2;
            (x2, x1, y2, y1) = (x1, x0, y1, y);
            y
        })
        .collect()
}

fn window_rms(x: &[f32], at: usize, len: usize) -> f32 {
    let end = (at + len).min(x.len());
    if at >= end {
        0.0
    } else {
        rms(&x[at..end])
    }
}

/// Loudest moment in the first 150 ms after `start` against `steady` (an RMS), dB, heard over
/// whole periods of `hz`: a window shorter than a period finds the crests of a peaked wave.
pub fn surge_db(x: &[f32], sr: f32, start: usize, hz: f32, steady: f32) -> f32 {
    let period = (sr / hz.max(20.0)).round().max(1.0) as usize;
    let window = period * ((SURGE_S * sr) as usize).div_ceil(period);
    let end = (start + (OVERSHOOT_S * sr) as usize).min(x.len());
    let peak = (start..end).step_by((window / 4).max(1)).map(|i| window_rms(x, i, window)).fold(0.0, f32::max);
    to_db(peak / steady.max(1e-9))
}

/// Onset of `note` in `x` (a note from `analyze_notes`). `None` if it never reaches 10 %.
pub fn analyze_onset(x: &[f32], sr: f32, note: &Note) -> Option<Onset> {
    let (s0, s1) = steady_range(note.start, note.end, sr);
    let steady = rms(&x[s0..s1]);
    let hf = highpass(x, sr, CLICK_HZ);
    let bright = highpass(x, sr, BRIGHT_HZ);
    let steady_hf = rms(&hf[s0..s1]).max(1e-9);
    let steady_share = (rms(&bright[s0..s1]) / steady.max(1e-9)).max(1e-6);

    let env = ((ENVELOPE_S * sr) as usize).max(1);
    let from = note.start.saturating_sub((SEARCH_BEFORE_S * sr) as usize);
    let level = |i: usize| window_rms(x, i, env);
    let onset = (from..s0).step_by(env).find(|&i| level(i) >= ONSET_FRACTION * steady)?;
    let ninety = (onset..s1).step_by(env).find(|&i| level(i) >= 0.9 * steady)?;
    let span = |s: f32| (onset..(onset + (s * sr) as usize).min(x.len())).step_by(env);
    let peak = span(OVERSHOOT_S).map(level).fold(0.0, f32::max);
    let click = span(CLICK_S).map(|i| window_rms(&hf, i, env)).fold(0.0, f32::max);
    let bw = (BRIGHT_WINDOW_S * sr) as usize;
    let share = (onset..onset + ((BRIGHT_S - BRIGHT_WINDOW_S) * sr) as usize)
        .step_by(env)
        .filter(|&i| level(i) >= 0.3 * steady)
        .map(|i| window_rms(&bright, i, bw) / window_rms(x, i, bw).max(1e-9))
        .fold(0.0, f32::max);
    Some(Onset {
        rise_ms: (ninety - onset) as f32 / sr * 1000.0,
        overshoot_db: to_db(peak / steady.max(1e-9)),
        click_db: to_db(click / steady_hf),
        bright_db: to_db(share.max(1e-6) / steady_share),
        surge_db: surge_db(x, sr, onset, midi_hz(note.pitch), steady),
    })
}

/// How the breath starts a note, as an EWI4000s sends it (measured on takes).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Gesture {
    /// A normal tongued attack: a step. The first breath message after silence is at ~¾ of
    /// the level, the next one at the level; note-on follows 9 ms after the first.
    Tongue,
    /// A pushed accent: the step overshoots the level by this share (takes: median +5 %,
    /// p90 +20 %) and settles back with a 50 ms time constant.
    Accent(f32),
    /// A breath attack: a linear rise over this many ms; note-on at the EWI's threshold.
    Breath(f32),
}

impl Gesture {
    /// `tongue`, `accent[:share]`, `breath:<ms>`.
    pub fn parse(s: &str) -> Option<Self> {
        let (kind, arg) = s.split_once(':').map_or((s, None), |(k, a)| (k, a.parse::<f32>().ok()));
        match kind {
            "tongue" => Some(Gesture::Tongue),
            "accent" => Some(Gesture::Accent(arg.unwrap_or(0.2))),
            "breath" => Some(Gesture::Breath(arg.unwrap_or(150.0))),
            _ => None,
        }
    }
}

/// EWI breath message interval while the breath changes.
const EWI_CC_S: f32 = 0.007;
/// Note-on after the first breath message of a tongued step.
const EWI_NOTE_ON_S: f32 = 0.009;
const EWI_STEP_FIRST: f32 = 0.75;
const ACCENT_SETTLE_S: f32 = 0.05;
/// Note-on/off threshold of a slow breath (0–127).
const EWI_SLOW_THRESHOLD: f32 = 10.0;

/// Any instrument played like an EWI: `gesture` to `breath`, held for `hold_s`, then the
/// breath released as a step (as measured: 80 % → silence in ~7 ms), note-off at its end.
/// Events land at their exact sample times.
pub fn play_like_ewi(
    inst: &mut dyn Instrument,
    sr: f32,
    note: u8,
    breath: f32,
    gesture: Gesture,
    hold_s: f32,
) -> Vec<f32> {
    let lead_s = 0.05;
    let mut events: Vec<(f32, u8, u8, u8)> = vec![(0.0, 0xb0, 2, 0)];
    let cc = |events: &mut Vec<(f32, u8, u8, u8)>, t: f32, v: f32| {
        events.push((lead_s + t, 0xb0, 2, v.round().clamp(0.0, 127.0) as u8))
    };
    let end_s = match gesture {
        Gesture::Tongue | Gesture::Accent(_) => {
            let over = if let Gesture::Accent(a) = gesture { 1.0 + a } else { 1.0 };
            cc(&mut events, 0.0, EWI_STEP_FIRST * breath * over);
            let mut t = EWI_CC_S;
            while t < hold_s {
                cc(&mut events, t, breath * (1.0 + (over - 1.0) * (-(t - EWI_CC_S) / ACCENT_SETTLE_S).exp()));
                t += EWI_CC_S;
            }
            events.push((lead_s + EWI_NOTE_ON_S, 0x90, note, 100));
            hold_s
        }
        Gesture::Breath(ramp_ms) => {
            let ramp_s = (ramp_ms / 1000.0).max(EWI_CC_S);
            let mut t = 0.0;
            let mut on = false;
            while t < hold_s {
                let v = breath * (t / ramp_s).min(1.0);
                cc(&mut events, t, v);
                if !on && v >= EWI_SLOW_THRESHOLD {
                    events.push((lead_s + t, 0x90, note, 100));
                    on = true;
                }
                t += EWI_CC_S;
            }
            hold_s
        }
    };
    cc(&mut events, end_s, 0.3 * breath);
    cc(&mut events, end_s + EWI_CC_S, 0.0);
    events.push((lead_s + end_s + EWI_CC_S, 0x80, note, 0));
    events.sort_by(|a, b| a.0.total_cmp(&b.0));

    let total = ((lead_s + end_s + 0.5) * sr) as usize;
    let mut out = vec![0.0; total];
    let mut pos = 0;
    for (t, status, d1, d2) in events {
        let at = ((t * sr) as usize).min(total);
        inst.render(&mut out[pos..at]);
        inst.midi(status, d1, d2);
        pos = at;
    }
    inst.render(&mut out[pos..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::note::analyze_notes;

    fn tone(sr: f32, attack_s: f32, click: bool) -> Vec<f32> {
        let mut x = vec![0.0; (0.3 * sr) as usize];
        for i in 0..(1.0 * sr) as usize {
            let t = i as f32 / sr;
            let a = (t / attack_s).min(1.0);
            // Brightness grows with level, as in a real attack.
            let s = (std::f32::consts::TAU * 220.0 * t).sin() + 0.3 * a * (std::f32::consts::TAU * 660.0 * t).sin();
            x.push(0.3 * a * s);
        }
        if click {
            let at = (0.3 * sr) as usize + 10;
            x[at] += 0.8;
        }
        x.extend(vec![0.0; (0.3 * sr) as usize]);
        x
    }

    #[test]
    fn a_slow_attack_is_slow_dark_and_clean_and_a_click_shows() {
        let sr = 48_000.0;
        let x = tone(sr, 0.03, false);
        let note = &analyze_notes(&x, sr, 8000.0)[0];
        let o = analyze_onset(&x, sr, note).unwrap();
        assert!((20.0..35.0).contains(&o.rise_ms), "{o:?}");
        assert!(o.overshoot_db.abs() < 1.0 && o.bright_db < 0.5, "{o:?}");
        let x = tone(sr, 0.03, true);
        let note = &analyze_notes(&x, sr, 8000.0)[0];
        let clicked = analyze_onset(&x, sr, note).unwrap();
        assert!(clicked.click_db > o.click_db + 20.0, "{clicked:?} vs {o:?}");
    }
}
