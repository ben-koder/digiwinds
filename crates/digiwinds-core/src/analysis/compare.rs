//! Compare analysed recordings with a spectral instrument profile.
//!
//! For each recorded note, render the model at the same pitch over a range of breath values
//! and pick the breath whose harmonic *shape* matches best. That gives three things to tune:
//! the remaining shape distance, the residual per frequency band (spectral envelope error),
//! and whether the implied breath and level follow the recorded dynamics.

use super::note::{measure, Spectrum};
use crate::instrument::{Profile, SpectralInstrument};
use crate::synth::midi_hz;
use crate::Instrument;

const SR: f32 = 48_000.0;
/// Harmonics weaker than this (relative to total) are compared at this floor.
const FLOOR_DB: f32 = -50.0;
const COARSE_BREATHS: [u8; 12] = [12, 22, 32, 42, 52, 62, 72, 82, 92, 104, 116, 127];
/// Third-octave band edges for residuals start here.
const BAND_LOW_HZ: f32 = 100.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Match {
    pub breath: u8,
    /// Weighted RMS difference of relative harmonic levels, dB.
    pub distance_db: f32,
    pub model: Spectrum,
}

/// The profile as heard in an anechoic recording: no room, no drift, no breath-pitch coupling.
pub fn anechoic(p: &Profile) -> Profile {
    Profile { room: 0.0, jitter_cents: 0.0, jitter_db: 0.0, breath_pitch_cents: 0.0, ..*p }
}

/// Steady spectrum of the model at `note`, `breath`.
pub fn model_spectrum(profile: &Profile, note: u8, breath: u8, max_hz: f32) -> Spectrum {
    let mut inst = SpectralInstrument::new(SR, profile);
    inst.midi(0xb0, 2, breath);
    let mut warm = vec![0.0; (SR * 0.02) as usize];
    inst.render(&mut warm);
    inst.midi(0x90, note, 100);
    // Soft low notes build up over a few hundred ms; measure after that.
    let mut buf = vec![0.0; (SR * 1.1) as usize];
    inst.render(&mut buf);
    measure(&buf[(SR * 0.7) as usize..], SR, midi_hz(note as f32), max_hz)
}

/// 1/k weights give every octave the same say.
pub fn shape_distance(a: &Spectrum, b: &Spectrum, max_hz: f32) -> f32 {
    let (mut sum, mut weight) = (0.0, 0.0);
    for k in 1..=a.harmonics.len().min(b.harmonics.len()) {
        if k as f32 * a.f0 > max_hz {
            break;
        }
        let d = a.relative_db(k).max(FLOOR_DB) - b.relative_db(k).max(FLOOR_DB);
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

/// Coarse breath grid, then refine ±4 around the best.
pub fn best_match(profile: &Profile, note: u8, recorded: &Spectrum, max_hz: f32) -> Match {
    let eval = |breath: u8| {
        let model = model_spectrum(profile, note, breath, max_hz);
        Match { breath, distance_db: shape_distance(recorded, &model, max_hz), model }
    };
    let pick = |a: Match, b: Match| if b.distance_db < a.distance_db { b } else { a };
    let coarse = COARSE_BREATHS.iter().map(|&b| eval(b)).reduce(pick).expect("grid is not empty");
    let lo = coarse.breath.saturating_sub(4).max(1);
    let hi = coarse.breath.saturating_add(4).min(127);
    (lo..=hi).step_by(2).map(eval).fold(coarse, pick)
}

/// Third-octave bands from `BAND_LOW_HZ`; returns (center Hz, sum, count) accumulators.
#[derive(Debug, Clone, Default)]
pub struct BandResidual {
    pub sum: Vec<f32>,
    pub count: Vec<u32>,
}

impl BandResidual {
    pub fn band_of(hz: f32) -> Option<usize> {
        (hz >= BAND_LOW_HZ).then(|| (3.0 * (hz / BAND_LOW_HZ).log2()).floor() as usize)
    }

    pub fn center(band: usize) -> f32 {
        BAND_LOW_HZ * ((band as f32 + 0.5) / 3.0).exp2()
    }

    /// Recorded minus model, per harmonic, where the recording is above the floor.
    pub fn add(&mut self, recorded: &Spectrum, model: &Spectrum, max_hz: f32) {
        for k in 1..=recorded.harmonics.len().min(model.harmonics.len()) {
            let hz = k as f32 * recorded.f0;
            let rec = recorded.relative_db(k);
            if hz > max_hz || rec < FLOOR_DB {
                continue;
            }
            let Some(band) = Self::band_of(hz) else { continue };
            if self.sum.len() <= band {
                self.sum.resize(band + 1, 0.0);
                self.count.resize(band + 1, 0);
            }
            self.sum[band] += rec - model.relative_db(k).max(FLOOR_DB);
            self.count[band] += 1;
        }
    }

    pub fn bands(&self) -> impl Iterator<Item = (f32, f32, u32)> + '_ {
        self.sum
            .iter()
            .zip(&self.count)
            .enumerate()
            .filter(|(_, (_, &n))| n > 0)
            .map(|(i, (s, &n))| (Self::center(i), s / n as f32, n))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrument::{CLARINET, FLUTE};

    #[test]
    fn a_model_render_matches_itself_at_its_own_breath() {
        let p = anechoic(&CLARINET);
        let target = model_spectrum(&p, 55, 72, 8000.0);
        let m = best_match(&p, 55, &target, 8000.0);
        assert!((m.breath as i32 - 72).abs() <= 4, "matched breath {}", m.breath);
        assert!(m.distance_db < 1.0, "self distance {}", m.distance_db);
    }

    #[test]
    fn different_instruments_are_far_apart() {
        let clarinet = model_spectrum(&anechoic(&CLARINET), 60, 90, 8000.0);
        let flute = model_spectrum(&anechoic(&FLUTE), 60, 90, 8000.0);
        assert!(shape_distance(&clarinet, &flute, 8000.0) > 6.0);
    }

    #[test]
    fn third_octave_bands_round_trip() {
        assert_eq!(BandResidual::band_of(100.0), Some(0));
        assert_eq!(BandResidual::band_of(200.0), Some(3));
        assert_eq!(BandResidual::band_of(90.0), None);
        let c = BandResidual::center(3);
        assert_eq!(BandResidual::band_of(c), Some(3));
    }
}
