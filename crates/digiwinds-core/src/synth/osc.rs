//! Band-limited analog waveforms used by both EWI oscillators.

use super::{A4_HZ, A4_MIDI};

pub fn midi_hz(note: f32) -> f32 {
    A4_HZ * ((note - A4_MIDI) / 12.0).exp2()
}

/// PolyBLEP residual. `t` and `dt` are in cycles (0..1).
#[inline]
pub fn poly_blep(t: f32, dt: f32) -> f32 {
    if dt <= 0.0 {
        return 0.0;
    }
    if t < dt {
        let x = t / dt;
        x + x - x * x - 1.0
    } else if t > 1.0 - dt {
        let x = (t - 1.0) / dt;
        x * x + x + x + 1.0
    } else {
        0.0
    }
}

/// PolyBLAMP residual for slope discontinuities (triangle corners).
#[inline]
fn poly_blamp(t: f32, dt: f32) -> f32 {
    if dt <= 0.0 {
        return 0.0;
    }
    if t < dt {
        let x = t / dt - 1.0;
        -x * x * x / 3.0
    } else if t > 1.0 - dt {
        let x = (t - 1.0) / dt + 1.0;
        x * x * x / 3.0
    } else {
        0.0
    }
}

#[inline]
pub fn mix_wave(phase: f32, dt: f32, pulse_width: f32, saw: f32, tri: f32, square: f32) -> f32 {
    let mix = saw.max(0.0) + tri.max(0.0) + square.max(0.0);
    if mix <= f32::EPSILON {
        return 0.0;
    }
    let mut y = 0.0;
    if saw > 0.0 {
        y += (2.0 * phase - 1.0 - poly_blep(phase, dt)) * saw;
    }
    if square > 0.0 {
        let pw = pulse_width.clamp(0.05, 0.95);
        let mut pulse = if phase < pw { 1.0 } else { -1.0 };
        pulse += poly_blep(phase, dt);
        pulse -= poly_blep((phase - pw).rem_euclid(1.0), dt);
        y += pulse * square;
    }
    if tri > 0.0 {
        let mut t = if phase < 0.5 { 4.0 * phase - 1.0 } else { 3.0 - 4.0 * phase };
        t += 4.0 * dt * (poly_blamp(phase, dt) - poly_blamp((phase + 0.5).rem_euclid(1.0), dt));
        y += t * tri;
    }
    y / mix
}

#[derive(Debug, Clone, Default)]
pub struct Oscillator {
    pub phase: f32,
}

impl Oscillator {
    pub fn reset(&mut self) {
        self.phase = 0.0;
    }

    /// Advance one sample. `dt` is frequency / sample rate.
    #[inline]
    pub fn tick(&mut self, dt: f32, pulse_width: f32, saw: f32, tri: f32, square: f32) -> f32 {
        let dt = dt.clamp(0.0, 0.49);
        let sample = mix_wave(self.phase, dt, pulse_width, saw, tri, square);
        self.phase += dt;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
        sample
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a4_is_440() {
        assert!((midi_hz(69.0) - 440.0).abs() < 1e-3);
        assert!((midi_hz(81.0) / midi_hz(69.0) - 2.0).abs() < 1e-4);
    }

    #[test]
    fn silent_when_mix_is_zero() {
        assert_eq!(mix_wave(0.25, 0.01, 0.5, 0.0, 0.0, 0.0), 0.0);
    }

    #[test]
    fn square_is_polar_at_quarter() {
        let sample = mix_wave(0.25, 0.001, 0.5, 0.0, 0.0, 1.0);
        assert!(sample > 0.5);
    }

    #[test]
    fn poly_blep_is_zero_in_the_middle() {
        assert_eq!(poly_blep(0.5, 0.01), 0.0);
    }

    #[test]
    fn waves_have_no_dc_and_stay_bounded() {
        for (saw, tri, sq) in [(1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0)] {
            let mut osc = Oscillator::default();
            let dt = 440.0 / 48_000.0;
            let frames = (48_000.0 / 440.0 * 50.0) as usize;
            let mut sum = 0.0;
            for _ in 0..frames {
                let y = osc.tick(dt, 0.5, saw, tri, sq);
                assert!(y.abs() <= 1.2);
                sum += y;
            }
            assert!((sum / frames as f32).abs() < 0.02, "dc for {saw},{tri},{sq}");
        }
    }
}
