//! Small stereo room: early reflections plus a short diffuse tail (RT60 ≈ 0.45 s).
//!
//! A dry model sounds unnatural; a long reverb hides it. Left and right get different
//! reflection patterns from one delay line, and the tail is a 4-line feedback delay network
//! whose outputs are decorrelated, so a centred instrument sounds like it is in a space.
//! All buffers are allocated in `new`.

use crate::synth::flush;

const EARLY_L: [(f32, f32); 6] =
    [(0.0071, 0.52), (0.0137, -0.38), (0.0193, 0.33), (0.0271, -0.26), (0.0349, 0.21), (0.0433, -0.15)];
const EARLY_R: [(f32, f32); 6] =
    [(0.0083, 0.50), (0.0119, -0.40), (0.0211, 0.32), (0.0247, -0.27), (0.0373, 0.20), (0.0409, -0.16)];
const EARLY_MAX_S: f32 = 0.045;
const TAIL_S: [f32; 4] = [0.0297, 0.0371, 0.0411, 0.0437];
const RT60_S: f32 = 0.45;
const TAIL_GAIN: f32 = 0.35;
/// Air and wall absorption: wet signal is darker than the direct sound.
const DAMP: f32 = 0.45;
/// Gentler in the tail: this filter acts on every pass through the loop.
const TAIL_DAMP: f32 = 0.2;

#[derive(Debug, Clone)]
struct Line {
    buf: Vec<f32>,
    idx: usize,
}

impl Line {
    fn new(len: usize) -> Self {
        Self { buf: vec![0.0; len.max(2)], idx: 0 }
    }

    #[inline]
    fn write(&mut self, x: f32) {
        self.buf[self.idx] = flush(x);
        self.idx = (self.idx + 1) % self.buf.len();
    }

    /// Sample written `delay` writes ago (1 = the latest).
    #[inline]
    fn tap(&self, delay: usize) -> f32 {
        let len = self.buf.len();
        self.buf[(self.idx + len - delay.clamp(1, len)) % len]
    }

    /// Oldest sample: the output of a delay line as long as the buffer.
    #[inline]
    fn out(&self) -> f32 {
        self.buf[self.idx]
    }

    fn clear(&mut self) {
        self.buf.fill(0.0);
        self.idx = 0;
    }
}

#[derive(Debug, Clone)]
pub struct Room {
    early: Line,
    taps: [[(usize, f32); 6]; 2],
    lp: [f32; 2],
    tail: [Line; 4],
    tail_lp: [f32; 4],
    tail_gain: [f32; 4],
}

impl Room {
    pub fn new(sample_rate: f32) -> Self {
        let n = |s: f32| (s * sample_rate.max(1.0)) as usize;
        Self {
            early: Line::new(n(EARLY_MAX_S)),
            taps: [EARLY_L.map(|(s, g)| (n(s), g)), EARLY_R.map(|(s, g)| (n(s), g))],
            lp: [0.0; 2],
            tail: TAIL_S.map(|s| Line::new(n(s))),
            tail_lp: [0.0; 4],
            // −60 dB after RT60 seconds: g = 10^(−3·delay/RT60).
            tail_gain: TAIL_S.map(|s| 10f32.powf(-3.0 * s / RT60_S)),
        }
    }

    pub fn reset(&mut self) {
        self.early.clear();
        for line in &mut self.tail {
            line.clear();
        }
        self.lp = [0.0; 2];
        self.tail_lp = [0.0; 4];
    }

    /// Returns (left, right) = dry + `mix` × room.
    #[inline]
    pub fn tick(&mut self, input: f32, mix: f32) -> (f32, f32) {
        self.early.write(input);
        let mut early = [0.0f32; 2];
        for (side, taps) in self.taps.iter().enumerate() {
            let e: f32 = taps.iter().map(|&(delay, gain)| self.early.tap(delay) * gain).sum();
            self.lp[side] = flush(e + (self.lp[side] - e) * DAMP);
            early[side] = self.lp[side];
        }
        let outs: [f32; 4] = std::array::from_fn(|i| self.tail[i].out());
        let mean = outs.iter().sum::<f32>() * 0.5;
        let feed = 0.5 * (early[0] + early[1]);
        for (((line, lp), gain), out) in self.tail.iter_mut().zip(&mut self.tail_lp).zip(&self.tail_gain).zip(outs) {
            // Householder mixing (x − 2/N·Σx) keeps the network lossless before the gains.
            let mixed = (out - mean) * gain;
            *lp = flush(mixed + (*lp - mixed) * TAIL_DAMP);
            line.write(feed + *lp);
        }
        let tail = [outs[0] - outs[2], outs[1] - outs[3]];
        (input + mix * (early[0] + TAIL_GAIN * tail[0]), input + mix * (early[1] + TAIL_GAIN * tail[1]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn impulse_decays_to_exact_zero_and_has_reflections() {
        let mut room = Room::new(48_000.0);
        let mut energy = 0.0;
        room.tick(1.0, 1.0);
        for _ in 0..4800 {
            let (l, r) = room.tick(0.0, 1.0);
            energy += l * l + r * r;
        }
        assert!(energy > 0.1, "no reflections: {energy}");
        let mut last = (1.0, 1.0);
        for _ in 0..(48_000 * 10) {
            last = room.tick(0.0, 1.0);
        }
        assert_eq!(last, (0.0, 0.0));
    }

    #[test]
    fn left_and_right_are_decorrelated_and_decay_like_a_small_room() {
        let mut room = Room::new(48_000.0);
        room.tick(1.0, 1.0);
        let wet: Vec<(f32, f32)> = (0..48_000).map(|_| room.tick(0.0, 1.0)).collect();
        let (lr, ll, rr) = wet.iter().fold((0.0, 0.0, 0.0), |(a, b, c), (l, r)| (a + l * r, b + l * l, c + r * r));
        let correlation = lr / (ll * rr).sqrt();
        assert!(correlation.abs() < 0.4, "L/R correlation {correlation}");
        let energy = |range: std::ops::Range<usize>| wet[range].iter().map(|(l, r)| l * l + r * r).sum::<f32>();
        // Tail windows 0.45 s apart (early reflections are over by 50 ms): about −60 dB per RT60.
        let decay_db = 10.0 * (energy(26_400..28_800) / energy(4_800..7_200)).log10();
        assert!(decay_db < -35.0 && decay_db > -75.0, "0.45 s later: {decay_db} dB");
    }

    #[test]
    fn zero_mix_is_dry() {
        let mut room = Room::new(48_000.0);
        assert_eq!(room.tick(0.25, 0.0), (0.25, 0.25));
    }
}
