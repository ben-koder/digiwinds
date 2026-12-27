//! The synth's own effects, at the output rate: ensemble chorus, echo, hall.

use std::f32::consts::TAU;

use super::profile::SynthProfile;
use crate::synth::flush;

const CHORUS_S: f32 = 0.011;
const CHORUS_MAX_S: f32 = 0.025;
const DELAY_MAX_S: f32 = 1.5;
const PREDELAY_S: f32 = 0.018;
/// Lengths without common divisors, so that the echoes do not line up.
const HALL_S: [f32; 8] = [0.0313, 0.0367, 0.0411, 0.0467, 0.0533, 0.0593, 0.0673, 0.0739];
const DIFFUSE_S: [f32; 4] = [0.0047, 0.0036, 0.0127, 0.0093];

#[derive(Debug, Clone)]
struct Line {
    buf: Vec<f32>,
    at: usize,
}

impl Line {
    fn new(len: usize) -> Self {
        Self { buf: vec![0.0; len.max(4)], at: 0 }
    }

    fn clear(&mut self) {
        self.buf.fill(0.0);
        self.at = 0;
    }

    #[inline]
    fn write(&mut self, x: f32) {
        self.buf[self.at] = flush(x);
        self.at += 1;
        if self.at == self.buf.len() {
            self.at = 0;
        }
    }

    /// `delay` samples back, between samples too.
    #[inline]
    fn read(&self, delay: f32) -> f32 {
        let len = self.buf.len();
        let d = delay.clamp(1.0, (len - 2) as f32);
        let whole = d as usize;
        // Not with %, which costs more than the rest of the hall together.
        let i = if self.at >= whole { self.at - whole } else { self.at + len - whole };
        let j = if i == 0 { len - 1 } else { i - 1 };
        self.buf[i] + (self.buf[j] - self.buf[i]) * (d - whole as f32)
    }

    #[inline]
    fn diffuse(&mut self, x: f32, delay: f32) -> f32 {
        let old = self.read(delay);
        let v = x - 0.6 * old;
        self.write(v);
        old + 0.6 * v
    }
}

#[derive(Debug, Clone)]
pub struct Effects {
    rate: f32,
    chorus: [Line; 2],
    turn: f32,
    echo: [Line; 2],
    echo_lp: [f32; 2],
    echo_len: f32,
    predelay: Line,
    diffuse: [Line; 4],
    hall: [Line; 8],
    hall_lp: [f32; 8],
    sway: f32,
}

/// How much of each effect to add for this block.
#[derive(Debug, Clone, Copy)]
pub struct Mixes {
    pub chorus: f32,
    pub delay: f32,
    pub hall: f32,
}

impl Effects {
    pub fn new(rate: f32) -> Self {
        let line = |s: f32| Line::new((s * rate) as usize + 8);
        Self {
            rate,
            chorus: [line(CHORUS_MAX_S), line(CHORUS_MAX_S)],
            turn: 0.0,
            echo: [line(DELAY_MAX_S), line(DELAY_MAX_S)],
            echo_lp: [0.0; 2],
            echo_len: 0.0,
            predelay: line(PREDELAY_S),
            diffuse: DIFFUSE_S.map(line),
            hall: HALL_S.map(|s| line(s + 0.001)),
            hall_lp: [0.0; 8],
            sway: 0.0,
        }
    }

    pub fn reset(&mut self) {
        for line in self.chorus.iter_mut().chain(&mut self.echo).chain(&mut self.diffuse).chain(&mut self.hall) {
            line.clear();
        }
        self.predelay.clear();
        (self.echo_lp, self.hall_lp) = ([0.0; 2], [0.0; 8]);
        (self.turn, self.sway, self.echo_len) = (0.0, 0.0, 0.0);
    }

    pub fn process(&mut self, p: &SynthProfile, m: Mixes, left: &mut [f32], right: &mut [f32]) {
        if p.chorus_mix > 0.0 || m.chorus > 0.0 {
            self.chorus(p, m.chorus, left, right);
        }
        if p.delay_mix > 0.0 || m.delay > 0.0 {
            self.echo(p, m.delay, left, right);
        }
        if p.hall_mix > 0.0 || m.hall > 0.0 {
            self.hall(p, m.hall, left, right);
        }
    }

    /// Three taps, a third of a turn apart, spread over the two sides.
    fn chorus(&mut self, p: &SynthProfile, mix: f32, left: &mut [f32], right: &mut [f32]) {
        let (step, depth) = (p.chorus_hz / self.rate, 0.001 * p.chorus_ms * self.rate);
        let dry = 1.0 - 0.3 * mix;
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            self.chorus[0].write(*l);
            self.chorus[1].write(*r);
            self.turn = (self.turn + step).fract();
            let tap = |line: &Line, third: f32| {
                line.read(CHORUS_S * self.rate + depth * ((self.turn + third / 3.0) * TAU).sin())
            };
            let middle = tap(&self.chorus[0], 1.0) + tap(&self.chorus[1], 1.0);
            let wet = [tap(&self.chorus[0], 0.0) + 0.35 * middle, tap(&self.chorus[1], 2.0) + 0.35 * middle];
            *l = *l * dry + 0.6 * mix * wet[0];
            *r = *r * dry + 0.6 * mix * wet[1];
        }
    }

    fn echo(&mut self, p: &SynthProfile, mix: f32, left: &mut [f32], right: &mut [f32]) {
        let len = 0.001 * p.delay_ms * self.rate;
        if self.echo_len == 0.0 {
            self.echo_len = len;
        }
        let damp = 1.0 - (-TAU * p.delay_damp_hz / self.rate).exp();
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            self.echo_len += (len - self.echo_len) * 1e-4;
            let out = [self.echo[0].read(self.echo_len), self.echo[1].read(self.echo_len)];
            for (lp, x) in self.echo_lp.iter_mut().zip(out) {
                *lp = flush(*lp + (x - *lp) * damp);
            }
            let [a, b] = self.echo_lp;
            let (straight, across) = (1.0 - p.ping_pong, p.ping_pong);
            let sum = 0.5 * (*l + *r);
            // Going to and fro, an echo enters on the left only.
            self.echo[0].write(*l * straight + sum * across + p.delay_feedback * (a * straight + b * across));
            self.echo[1].write(*r * straight + p.delay_feedback * (b * straight + a * across));
            let second = b * straight + across * b;
            *l += mix * a;
            *r += mix * second;
        }
    }

    /// Eight delay lines that feed each other through a mixture that keeps all energy; what each
    /// pass loses gives the reverberation time.
    fn hall(&mut self, p: &SynthProfile, mix: f32, left: &mut [f32], right: &mut [f32]) {
        let keep = HALL_S.map(|s| 10f32.powf(-3.0 * s / p.hall_s.max(0.05)));
        let damp = 1.0 - (-TAU * p.hall_damp_hz / self.rate).exp();
        let predelay = PREDELAY_S * self.rate;
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            self.predelay.write(0.5 * (*l + *r));
            let mut x = self.predelay.read(predelay);
            for (line, s) in self.diffuse.iter_mut().zip(DIFFUSE_S) {
                x = line.diffuse(x, s * self.rate);
            }
            self.sway = (self.sway + 0.7 / self.rate).fract();
            // Two lines change their length a little, which keeps single tones from ringing.
            let sway = 0.0004 * self.rate * (self.sway * TAU).sin();
            let mut out = [0.0f32; 8];
            for (i, o) in out.iter_mut().enumerate() {
                let move_by = [sway, 0.0, 0.0, -sway, 0.0, 0.0, 0.0, 0.0][i];
                let y = self.hall[i].read(HALL_S[i] * self.rate + move_by);
                self.hall_lp[i] = flush(self.hall_lp[i] + (y - self.hall_lp[i]) * damp);
                *o = self.hall_lp[i] * keep[i];
            }
            let mean = 0.25 * out.iter().sum::<f32>();
            for (i, line) in self.hall.iter_mut().enumerate() {
                line.write(x * if i % 2 == 0 { 0.35 } else { -0.35 } + out[i] - mean);
            }
            *l += mix * (out[0] - out[3] + out[4] - out[7]);
            *r += mix * (out[1] - out[2] + out[5] - out[6]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;

    fn run(p: &SynthProfile, m: Mixes, seconds: f32) -> (Vec<f32>, Vec<f32>) {
        let mut fx = Effects::new(SR);
        let n = (seconds * SR) as usize;
        let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
        (l[0], r[0]) = (1.0, 1.0);
        fx.process(p, m, &mut l, &mut r);
        (l, r)
    }

    #[test]
    fn hall_dies_away_in_its_time_and_differs_between_the_sides() {
        let p = SynthProfile { hall_mix: 1.0, hall_s: 2.0, hall_damp_hz: 18_000.0, ..SynthProfile::INIT };
        let (l, r) = run(&p, Mixes { chorus: 0.0, delay: 0.0, hall: 1.0 }, 2.0);
        let db = |x: &[f32], at: f32| {
            let i = (at * SR) as usize;
            10.0 * (x[i..i + 4800].iter().map(|v| v * v).sum::<f32>() / 4800.0).log10()
        };
        let per_second = db(&l, 0.3) - db(&l, 1.3);
        assert!((24.0..42.0).contains(&per_second), "{per_second} dB per second, expected about 30");
        let (mut both, mut each) = (0.0, 0.0);
        for (a, b) in l.iter().zip(&r).skip(4800) {
            (both, each) = (both + a * b, each + 0.5 * (a * a + b * b));
        }
        assert!((both / each).abs() < 0.3);
    }

    #[test]
    fn echo_comes_when_it_should_and_crosses_over() {
        let p = SynthProfile { delay_mix: 0.5, delay_ms: 250.0, ping_pong: 1.0, hall_mix: 0.0, ..SynthProfile::INIT };
        let (l, r) = run(&p, Mixes { chorus: 0.0, delay: 0.5, hall: 0.0 }, 1.0);
        let peak = |x: &[f32], at: f32| {
            let i = (at * SR) as usize;
            x[i - 100..i + 100].iter().fold(0.0f32, |m, v| m.max(v.abs()))
        };
        assert!(peak(&l, 0.25) > 0.05 && peak(&r, 0.25) < 1e-6);
        assert!(peak(&r, 0.5) > 0.005 && peak(&l, 0.5) < 1e-6);
    }
}
