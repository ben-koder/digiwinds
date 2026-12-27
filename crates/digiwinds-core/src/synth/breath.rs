//! Breath mapping used by both oscillators and the preview engine.

/// Map a 0–127 MIDI breath value through the stored threshold / attain / curve.
///
/// `threshold` is the stored 0–127 value. `attain` stretches how quickly the
/// remaining range opens. `curve` 64 is linear; below is concave, above convex.
pub fn map_breath(raw: f32, threshold: u8, attain: u8, curve: u8) -> f32 {
    let x = (raw / 127.0).clamp(0.0, 1.0);
    let thresh = threshold as f32 / 127.0;
    if x <= thresh {
        return 0.0;
    }
    let span = (1.0 - thresh).max(1e-4);
    let mut y = (x - thresh) / span;
    let attain_amt = attain as f32 / 127.0;
    y = y.powf(1.0 + attain_amt * 2.0);
    let c = (curve as f32 - 64.0) / 64.0;
    if c.abs() > 1e-4 {
        let exp = 2f32.powf(c * 2.0);
        y = y.powf(exp);
    }
    y.clamp(0.0, 1.0)
}

/// One-pole smoother for 7-bit breath CC.
///
/// Time constant is deliberately short: every millisecond here is onset latency.
/// 1.5 ms still removes 7-bit zipper steps at typical EWI CC rates.
#[derive(Debug, Clone)]
pub struct BreathSmoother {
    current: f32,
    tau_s: f32,
}

impl Default for BreathSmoother {
    fn default() -> Self {
        Self { current: 0.0, tau_s: 0.0015 }
    }
}

impl BreathSmoother {
    pub fn reset(&mut self) {
        self.current = 0.0;
    }

    /// Advance `frames` samples toward `target` and return the new value.
    pub fn advance(&mut self, target: f32, frames: usize, sample_rate: f32) -> f32 {
        let t = frames as f32 / sample_rate.max(1.0);
        let coeff = 1.0 - (-t / self.tau_s).exp();
        self.current += (target - self.current) * coeff;
        if (target - self.current).abs() < 1e-4 {
            self.current = target;
        }
        self.current
    }

    pub fn value(&self) -> f32 {
        self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn below_threshold_is_zero() {
        assert_eq!(map_breath(20.0, 40, 0, 64), 0.0);
        assert!(map_breath(80.0, 40, 0, 64) > 0.3);
    }

    #[test]
    fn full_breath_is_one() {
        assert!((map_breath(127.0, 0, 0, 64) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn higher_curve_is_quieter_in_the_middle() {
        let linear = map_breath(64.0, 0, 0, 64);
        let convex = map_breath(64.0, 0, 0, 100);
        assert!(convex < linear);
    }

    #[test]
    fn smoother_reaches_90_percent_within_4ms() {
        let mut s = BreathSmoother::default();
        let sr = 48_000.0;
        let mut frames = 0;
        while s.value() < 0.9 * 127.0 {
            s.advance(127.0, 16, sr);
            frames += 16;
        }
        assert!(frames as f32 / sr < 0.004, "breath onset took {frames} frames");
    }
}
