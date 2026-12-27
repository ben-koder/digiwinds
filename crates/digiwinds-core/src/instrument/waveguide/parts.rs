//! Building blocks for the waveguide models: fractional delay, loop filters, noise.
//! Everything is allocated in `new`; the per-sample methods never allocate.

use crate::synth::flush;

/// Circular delay line read with 3rd-order Lagrange interpolation, so pitch can move
/// continuously (slurs, glide, vibrato) without zipper noise.
#[derive(Debug, Clone)]
pub struct Delay {
    buf: Vec<f32>,
    mask: usize,
    idx: usize,
}

impl Delay {
    pub fn new(min_len: usize) -> Self {
        let len = min_len.max(8).next_power_of_two();
        Self { buf: vec![0.0; len], mask: len - 1, idx: 0 }
    }

    /// Longest usable delay in samples.
    pub fn max_delay(&self) -> f32 {
        (self.buf.len() - 3) as f32
    }

    pub fn clear(&mut self) {
        self.buf.fill(0.0);
        self.idx = 0;
    }

    #[inline]
    pub fn push(&mut self, x: f32) {
        self.buf[self.idx] = flush(x);
        self.idx = (self.idx + 1) & self.mask;
    }

    /// The input of `delay` pushes ago (1 = the latest), fractional; `delay` is clamped to ≥ 2.
    #[inline]
    pub fn tap(&self, delay: f32) -> f32 {
        let d = delay.clamp(2.0, self.max_delay());
        let whole = d as usize;
        let x = d - whole as f32;
        let at = |k: usize| self.buf[self.idx.wrapping_sub(k) & self.mask];
        let (ym1, y0, y1, y2) = (at(whole - 1), at(whole), at(whole + 1), at(whole + 2));
        let (xm1, xm2, xp1) = (x - 1.0, x - 2.0, x + 1.0);
        -x * xm1 * xm2 / 6.0 * ym1 + xp1 * xm1 * xm2 * 0.5 * y0 - xp1 * x * xm2 * 0.5 * y1 + xp1 * x * xm1 / 6.0 * y2
    }
}

/// One-pole low-pass `y = (1-a)·x + a·y₁` (unity gain at DC).
#[derive(Debug, Clone, Copy, Default)]
pub struct OnePole {
    pub a: f32,
    y: f32,
}

impl OnePole {
    pub fn set_hz(&mut self, hz: f32, sr: f32) {
        self.a = (-std::f32::consts::TAU * hz.clamp(1.0, 0.49 * sr) / sr).exp();
    }

    #[inline]
    pub fn tick(&mut self, x: f32) -> f32 {
        self.y = flush(x + (self.y - x) * self.a);
        self.y
    }

    pub fn reset(&mut self) {
        self.y = 0.0;
    }

    /// |H| at `hz`.
    pub fn lowpass_magnitude(&self, hz: f32, sr: f32) -> f32 {
        let w = std::f32::consts::TAU * hz / sr;
        let den = (1.0 - self.a * w.cos(), self.a * w.sin());
        (1.0 - self.a) / (den.0 * den.0 + den.1 * den.1).sqrt().max(1e-30)
    }

    /// |1 − H| at `hz`: the high-pass `x − lowpass(x)`.
    pub fn highpass_magnitude(&self, hz: f32, sr: f32) -> f32 {
        let w = std::f32::consts::TAU * hz / sr;
        // 1 − (1−a)/(1 − a e^{-jw}) = a (1 − e^{-jw}) / (1 − a e^{-jw}).
        let num = (self.a * (1.0 - w.cos()), self.a * w.sin());
        let den = (1.0 - self.a * w.cos(), self.a * w.sin());
        ((num.0 * num.0 + num.1 * num.1) / (den.0 * den.0 + den.1 * den.1).max(1e-30)).sqrt()
    }

    /// Phase delay in samples at `hz`.
    pub fn phase_delay(&self, hz: f32, sr: f32) -> f32 {
        let w = std::f32::consts::TAU * hz / sr;
        let (s, c) = w.sin_cos();
        // H = (1-a) / (1 - a e^{-jw}); arg H = -atan(a sin w / (1 - a cos w)).
        (self.a * s).atan2(1.0 - self.a * c) / w.max(1e-6)
    }
}

/// DC blocker `y = x - x₁ + r·y₁`; needed in loops that inject a mean flow.
#[derive(Debug, Clone, Copy)]
pub struct DcBlock {
    r: f32,
    x1: f32,
    y1: f32,
}

impl DcBlock {
    pub fn new(sr: f32, hz: f32) -> Self {
        Self { r: (-std::f32::consts::TAU * hz / sr).exp(), x1: 0.0, y1: 0.0 }
    }

    #[inline]
    pub fn tick(&mut self, x: f32) -> f32 {
        let y = flush(x - self.x1 + self.r * self.y1);
        self.x1 = x;
        self.y1 = y;
        y
    }

    pub fn reset(&mut self) {
        self.x1 = 0.0;
        self.y1 = 0.0;
    }

    pub fn pole(&self) -> f32 {
        self.r
    }

    /// Phase delay in samples at `hz` (negative: a high-pass leads).
    pub fn phase_delay(&self, hz: f32, sr: f32) -> f32 {
        let w = std::f32::consts::TAU * hz / sr;
        // H = (1 - e^{-jw}) / (1 - r e^{-jw}).
        let num = (1.0 - w.cos(), w.sin());
        let den = (1.0 - self.r * w.cos(), self.r * w.sin());
        -(num.1.atan2(num.0) - den.1.atan2(den.0)) / w.max(1e-6)
    }
}

/// Transposed direct form II biquad.
#[derive(Debug, Clone, Copy, Default)]
pub struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    s: [f32; 2],
}

impl Biquad {
    /// RBJ peaking EQ: a fixed body or radiation resonance.
    pub fn set_peak(&mut self, hz: f32, db: f32, octaves: f32, sr: f32) {
        let a = 10f32.powf(db / 40.0);
        let w = std::f32::consts::TAU * hz.clamp(10.0, 0.45 * sr) / sr;
        let (s, c) = w.sin_cos();
        let alpha = s * (std::f32::consts::LN_2 / 2.0 * octaves.max(0.05) * w / s).sinh();
        let a0 = 1.0 + alpha / a;
        self.b = [(1.0 + alpha * a) / a0, -2.0 * c / a0, (1.0 - alpha * a) / a0];
        self.a = [-2.0 * c / a0, (1.0 - alpha / a) / a0];
    }

    /// |H| at `hz`.
    pub fn magnitude(&self, hz: f32, sr: f32) -> f32 {
        let w = std::f32::consts::TAU * hz / sr;
        let (c1, s1) = (w.cos(), -w.sin());
        let (c2, s2) = ((2.0 * w).cos(), -(2.0 * w).sin());
        let num = (self.b[0] + self.b[1] * c1 + self.b[2] * c2, self.b[1] * s1 + self.b[2] * s2);
        let den = (1.0 + self.a[0] * c1 + self.a[1] * c2, self.a[0] * s1 + self.a[1] * s2);
        ((num.0 * num.0 + num.1 * num.1) / (den.0 * den.0 + den.1 * den.1).max(1e-30)).sqrt()
    }

    #[inline]
    pub fn tick(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.s[0];
        self.s[0] = flush(self.b[1] * x - self.a[0] * y + self.s[1]);
        self.s[1] = flush(self.b[2] * x - self.a[1] * y);
        y
    }

    pub fn reset(&mut self) {
        self.s = [0.0; 2];
    }
}

/// Halves the sample rate: two chains of all-pass filters whose sum lets the lower half through and
/// whose difference would be the upper half (12th order, about 100 dB down from 0.51 of the new rate).
/// Its delay is a few samples in the middle of the band.
#[derive(Debug, Clone, Copy, Default)]
pub struct HalfBand {
    first: Option<f32>,
    /// Per chain and stage: the last input and output.
    s: [[(f32, f32); 6]; 2],
}

const HALF_BAND: [[f32; 6]; 2] = [
    [0.036_681_502, 0.274_631_76, 0.561_099, 0.769_741_83, 0.892_260_82, 0.962_094_55],
    [0.136_547_62, 0.423_138_62, 0.677_54, 0.839_889_62, 0.931_542, 0.987_816_4],
];

impl HalfBand {
    /// Every second sample gives one of the lower rate.
    #[inline]
    pub fn push(&mut self, x: f32) -> Option<f32> {
        let Some(first) = self.first.take() else {
            self.first = Some(x);
            return None;
        };
        let mut sum = 0.0;
        // The later sample passes the chain with the shorter delay.
        for ((chain, a), mut x) in self.s.iter_mut().zip(&HALF_BAND).zip([x, first]) {
            for ((x1, y1), a) in chain.iter_mut().zip(a) {
                let y = flush(*x1 + a * (x - *y1));
                (*x1, *y1) = (x, y);
                x = y;
            }
            sum += x;
        }
        Some(0.5 * sum)
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// White noise spreads over all that a rate holds, so at a higher one less of it is heard. This makes
/// up for it: the sounds were made at 48 kHz.
pub fn noise_gain(sample_rate: f32) -> f32 {
    (sample_rate / 48_000.0).sqrt()
}

/// xorshift32 white noise in -1..1.
#[derive(Debug, Clone, Copy)]
pub struct Noise(u32);

impl Default for Noise {
    fn default() -> Self {
        Self(0x9e37_79b9)
    }
}

impl Noise {
    #[inline]
    pub fn white(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_band_keeps_the_lower_half_and_drops_the_rest() {
        let gain = |hz: f32| {
            let mut half = HalfBand::default();
            let tone = (0..48_000).map(|i| (std::f64::consts::TAU * f64::from(hz) * i as f64 / 96_000.0).sin() as f32);
            let out: Vec<f32> = tone.filter_map(|x| half.push(x)).collect();
            let power = out[12_000..].iter().map(|y| y * y).sum::<f32>() / 12_000.0;
            10.0 * (2.0 * power + 1e-30).log10()
        };
        for hz in [100.0, 1000.0, 10_000.0, 20_000.0, 23_000.0] {
            assert!(gain(hz).abs() < 0.05, "{hz} Hz: {} dB", gain(hz));
        }
        for hz in [25_000.0, 30_000.0, 40_000.0, 47_000.0] {
            assert!(gain(hz) < -90.0, "{hz} Hz: {} dB", gain(hz));
        }
    }

    #[test]
    fn fractional_delay_is_exact_on_a_ramp() {
        let mut d = Delay::new(64);
        for i in 0..40 {
            d.push(i as f32);
        }
        // Latest push is 39 at delay 1; a cubic interpolator reproduces a ramp exactly.
        assert!((d.tap(5.0) - 35.0).abs() < 1e-4);
        assert!((d.tap(7.25) - 32.75).abs() < 1e-4);
    }

    #[test]
    fn one_pole_phase_delay_matches_a_measured_sine() {
        let sr = 48_000.0;
        let mut lp = OnePole::default();
        lp.set_hz(2000.0, sr);
        let hz = 440.0;
        let expected = lp.phase_delay(hz, sr);
        let mut prev = 0.0;
        let mut crossing = None;
        for n in 0..4800 {
            let y = lp.tick((std::f32::consts::TAU * hz * n as f32 / sr).sin());
            if n > 2400 && prev < 0.0 && y >= 0.0 && crossing.is_none() {
                crossing = Some(n as f32 - 1.0 + prev / (prev - y));
            }
            prev = y;
        }
        let lag = crossing.unwrap() % (sr / hz);
        assert!((lag - expected).abs() < 0.05, "measured {lag} vs {expected}");
    }
}
