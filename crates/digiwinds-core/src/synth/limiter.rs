//! Keeps what adds up (effects, parts, a volume above unity) inside full scale without the sound
//! of clipping.
//!
//! A curve that bends each sample is heard as grit for as long as the sound is loud. Here the
//! curve is applied to the *peak level* instead: only the first wave that goes over is rounded by
//! it, then the gain it asks for stays for longer than a wave lasts, and a steady tone comes out as
//! it went in, only softer. There is no look-ahead, so nothing is delayed.

/// Longer than one wave of the lowest notes.
const HOLD_S: f32 = 0.03;
const RELEASE_S: f32 = 0.2;
/// The crests of one tone are not all met by a sample at their highest.
const SAME: f32 = 0.98;

#[derive(Debug, Clone)]
pub struct Limiter {
    knee: f32,
    ceiling: f32,
    hold: u32,
    release: f32,
    peak: f32,
    held: u32,
    gain: f32,
}

impl Limiter {
    /// Leaves levels up to `knee` alone; none gets above `ceiling`.
    pub fn new(sample_rate: f32, knee: f32, ceiling: f32) -> Self {
        let mut made = Self { knee, ceiling, hold: 0, release: 0.0, peak: 0.0, held: 0, gain: 1.0 };
        made.set_rate(sample_rate);
        made
    }

    pub fn set_rate(&mut self, sample_rate: f32) {
        let rate = sample_rate.max(1.0);
        self.hold = (HOLD_S * rate) as u32;
        self.release = (-1.0 / (RELEASE_S * rate)).exp();
        self.reset();
    }

    pub fn reset(&mut self) {
        (self.peak, self.held, self.gain) = (0.0, 0, 1.0);
    }

    /// The gain for a frame whose loudest channel has this level.
    #[inline]
    pub fn gain(&mut self, level: f32) -> f32 {
        let before = self.peak;
        if level > self.peak {
            (self.peak, self.held) = (level, self.hold);
        } else if level > self.peak * SAME {
            self.held = self.hold;
        } else if self.held > 0 {
            self.held -= 1;
        } else {
            self.peak = level.max(self.peak * self.release);
        }
        if self.peak != before {
            let over = self.peak - self.knee;
            self.gain = if over > 0.0 {
                let room = self.ceiling - self.knee;
                (self.knee + room * (over / room).tanh()) / self.peak
            } else {
                1.0
            };
        }
        self.gain
    }

    /// One gain for both channels, which keeps the image where it is.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right) {
            let gain = self.gain(l.abs().max(r.abs()));
            *l *= gain;
            *r *= gain;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    fn tone(hz: f32, level: f32, seconds: f32) -> Vec<f32> {
        let step = std::f32::consts::TAU * hz / RATE;
        (0..(seconds * RATE) as usize).map(|i| level * (step * i as f32).sin()).collect()
    }

    fn limited(input: &[f32]) -> Vec<f32> {
        let (mut left, mut right) = (input.to_vec(), input.to_vec());
        Limiter::new(RATE, 0.8, 1.0).process(&mut left, &mut right);
        assert_eq!(left, right);
        left
    }

    #[test]
    fn ordinary_levels_pass_unchanged() {
        let input = tone(220.0, 0.8, 0.1);
        assert_eq!(limited(&input), input);
    }

    #[test]
    fn nothing_gets_above_the_ceiling() {
        for level in [0.9, 1.3, 4.0, 100.0] {
            let out = limited(&tone(97.0, level, 0.3));
            let peak = out.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            assert!(peak > 0.8 && peak <= 1.0, "{level}: {peak}");
        }
    }

    #[test]
    fn a_steady_loud_tone_keeps_its_shape() {
        for hz in [40.0, 110.0, 880.0] {
            let input = tone(hz, 1.6, 0.5);
            let out = limited(&input);
            // One gain throughout, once the first wave is over.
            let (x, y) = (&input[4800..], &out[4800..]);
            let gain = x.iter().zip(y).map(|(x, y)| x * y).sum::<f32>() / x.iter().map(|x| x * x).sum::<f32>();
            let error = x.iter().zip(y).map(|(x, y)| (y - x * gain).powi(2)).sum::<f32>();
            let share = (error / y.iter().map(|y| y * y).sum::<f32>()).sqrt();
            assert!(share < 1e-3, "{hz} Hz: {share}");
        }
    }

    #[test]
    fn it_lets_go_when_the_loud_part_is_over() {
        let mut input = tone(220.0, 2.0, 0.1);
        input.extend(tone(220.0, 0.5, 1.0));
        let out = limited(&input);
        assert_eq!(out[out.len() - 480..], input[input.len() - 480..]);
    }
}
