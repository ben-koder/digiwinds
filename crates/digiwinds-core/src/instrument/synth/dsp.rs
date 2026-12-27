//! The synth's building blocks. All run at the raised rate inside the voice, but for the effects.

use std::f32::consts::{PI, TAU};

use super::four::{Four, Number};
use super::profile::Kind;
use crate::synth::flush;

/// tanh(x) / x, how much of a signal a saturating stage lets through, as a fraction: over and under.
/// Within 1e-4 of the exact value.
#[inline(always)]
fn tanh_fraction<T: Number>(x: T) -> (T, T) {
    let of = T::of;
    let x2 = x * x;
    let over = of(135_135.0) + x2 * (of(17_325.0) + x2 * (of(378.0) + x2));
    let under = of(135_135.0) + x2 * (of(62_370.0) + x2 * (of(3_150.0) + x2 * of(28.0)));
    (T::above(x2, 23.0, of(1.0), over), T::above(x2, 23.0, x.abs(), under))
}

/// Four saturating one-pole lowpasses in a feedback loop without delay (the transistor ladder).
/// Its input and each stage have their own tanh: a comparison with circuit simulations found that
/// leaving any of them out changes the overtones several times as much as which solver is used
/// (Oyama, DAFx 2026).
#[derive(Debug, Clone, Default)]
pub struct Ladder {
    s: [f32; 4],
    /// What went into each saturation, that of the loop's input first; the start for the next
    /// sample's search.
    v: [f32; 5],
}

/// Rounds of the search for the loop's fixed point. The start is one sample old, so it is close.
/// With two, bright and resonant sounds would be off by up to 30 dB more.
const LADDER_ROUNDS: usize = 3;

/// One sample through a ladder, or through four at once. `g` = tan(pi cutoff / rate), `k` = feedback,
/// self-oscillating from 4. The outputs after the stages are `v[1]` to `v[4]`.
#[inline(always)]
fn ladder_step<T: Number>(s: &mut [T; 4], v: &mut [T; 5], input: T, g: T, k: T, rounds: usize) {
    let one = T::of(1.0);
    for _ in 0..rounds {
        // Each saturation counts as a gain, p = over / under, from what went into it last. With it a
        // stage is v = (s + g * what comes in) / (1 + g * p), and gives p * v to the next. Both have
        // the same denominator once the fractions are written out: one division does for a stage.
        let [first, stages @ ..] = v.map(tanh_fraction);
        let mut keeps = [one; 4];
        let mut gives = [one; 4];
        for i in 0..4 {
            let (over, under) = stages[i];
            let share = one / (under + g * over);
            (keeps[i], gives[i]) = (under * share, over * share);
        }
        // The last stage's v, linear in what goes into the first: v = a * x + b.
        let (mut a, mut b) = (one, T::of(0.0));
        for i in 0..4 {
            let part = if i < 3 { gives[i] } else { keeps[i] };
            (a, b) = (g * a * part, (s[i] + g * b) * part);
        }
        // x is what the input's saturation gives, of the input less the feedback.
        let (over, under) = first;
        let u = (input - k * b) / (under + k * a * over);
        v[0] = u * under;
        let mut x = u * over;
        for i in 0..4 {
            let sum = s[i] + g * x;
            (v[i + 1], x) = (sum * keeps[i], sum * gives[i]);
        }
    }
    for i in 0..4 {
        s[i] = (T::of(2.0) * v[i + 1] - s[i]).flushed();
    }
    *v = v.map(T::flushed);
}

/// A block for one ladder. The signal is replaced by what comes out.
pub struct LadderBlock<'a> {
    pub ladder: &'a mut Ladder,
    pub signal: &'a mut [f32],
    pub g: &'a [f32],
    pub k: &'a [f32],
    /// Whether the output is that of the fourth stage, or of the second.
    pub four: bool,
}

impl LadderBlock<'_> {
    fn alone(&mut self) {
        let Ladder { s, v } = self.ladder;
        for ((x, &g), &k) in self.signal.iter_mut().zip(self.g).zip(self.k) {
            ladder_step(s, v, *x, g, k, LADDER_ROUNDS);
            *x = if self.four { v[4] } else { v[2] };
        }
    }
}

/// Runs blocks of the same length, four at a time where there are more than one. What comes out
/// does not depend on which ran together.
pub fn ladders(blocks: &mut [Option<LadderBlock>]) {
    for group in blocks.chunks_mut(Four::LANES) {
        let count = group.iter().flatten().count();
        if count > 1 {
            together(group);
        } else {
            group.iter_mut().flatten().for_each(LadderBlock::alone);
        }
    }
}

fn together(group: &mut [Option<LadderBlock>]) {
    let length = group.iter().flatten().map(|b| b.signal.len()).min().unwrap_or(0);
    let gather = |of: &dyn Fn(&LadderBlock) -> f32| {
        let mut four = [0.0; Four::LANES];
        for (x, block) in four.iter_mut().zip(group.iter()) {
            *x = block.as_ref().map_or(0.0, of);
        }
        Four::load(four)
    };
    let mut s: [Four; 4] = std::array::from_fn(|i| gather(&|b| b.ladder.s[i]));
    let mut v: [Four; 5] = std::array::from_fn(|i| gather(&|b| b.ladder.v[i]));
    for j in 0..length {
        let (mut input, mut g, mut k) = ([0.0; Four::LANES], [0.0; Four::LANES], [0.0; Four::LANES]);
        for (lane, block) in group.iter().enumerate() {
            if let Some(b) = block {
                (input[lane], g[lane], k[lane]) = (b.signal[j], b.g[j], b.k[j]);
            }
        }
        ladder_step(&mut s, &mut v, Four::load(input), Four::load(g), Four::load(k), LADDER_ROUNDS);
        let (two, four) = (v[2].store(), v[4].store());
        for (lane, block) in group.iter_mut().enumerate() {
            if let Some(b) = block {
                b.signal[j] = if b.four { four[lane] } else { two[lane] };
            }
        }
    }
    let (s, v) = (s.map(Four::store), v.map(Four::store));
    for (lane, block) in group.iter_mut().enumerate() {
        if let Some(b) = block {
            *b.ladder = Ladder { s: s.map(|x| x[lane]), v: v.map(|x| x[lane]) };
        }
    }
}

/// A clean filter with lowpass, bandpass and highpass outputs, and the bell used for the body.
#[derive(Debug, Clone, Default)]
pub struct StateVariable {
    ic: [f32; 2],
}

impl StateVariable {
    /// (low, band, high); `band` has unit gain at the centre once multiplied by `k` = 1 / Q.
    #[inline]
    pub fn tick(&mut self, input: f32, g: f32, k: f32) -> (f32, f32, f32) {
        let a1 = 1.0 / (1.0 + g * (g + k));
        let v3 = input - self.ic[1];
        let v1 = a1 * (self.ic[0] + g * v3);
        let v2 = self.ic[1] + g * v1;
        self.ic = [flush(2.0 * v1 - self.ic[0]), flush(2.0 * v2 - self.ic[1])];
        (v2, v1, input - k * v1 - v2)
    }
}

/// tan(pi f / rate), kept inside what the filters can do.
#[inline]
pub fn warp(hz: f32, rate: f32) -> f32 {
    (PI * (hz / rate).clamp(1e-4, 0.45)).tan()
}

/// Correction after (`t` 0..1 samples since) and before (-1..0) a jump of height 2.
#[inline]
fn blep(t: f32) -> f32 {
    if (0.0..1.0).contains(&t) {
        t + t - t * t - 1.0
    } else if (-1.0..0.0).contains(&t) {
        t * t + t + t + 1.0
    } else {
        0.0
    }
}

/// The same for a corner whose slope changes by 2 per sample.
#[inline]
fn blamp(t: f32) -> f32 {
    let x = 1.0 - t.abs();
    if x > 0.0 {
        x * x * x / 3.0
    } else {
        0.0
    }
}

/// The mixture of a wave layer.
#[derive(Debug, Clone, Copy, Default)]
pub struct Mix {
    pub saw: f32,
    pub pulse: f32,
    pub triangle: f32,
    pub sine: f32,
    pub width: f32,
}

impl Mix {
    #[inline]
    pub fn towards(&self, to: &Self, part: f32) -> Self {
        let mix = |a: f32, b: f32| a + (b - a) * part;
        Self {
            saw: mix(self.saw, to.saw),
            pulse: mix(self.pulse, to.pulse),
            triangle: mix(self.triangle, to.triangle),
            sine: mix(self.sine, to.sine),
            width: mix(self.width, to.width),
        }
    }

    /// The wave at `phase` as drawn, jumps and all, without the pulse's offset.
    #[inline]
    fn drawn(&self, phase: f32) -> f32 {
        let mut y = self.saw * (2.0 * phase - 1.0);
        if self.pulse != 0.0 {
            y += self.pulse * (if phase < self.width { 1.0 } else { -1.0 } - (2.0 * self.width - 1.0));
        }
        if self.triangle != 0.0 {
            y += self.triangle * (4.0 * (phase - 0.5).abs() - 1.0);
        }
        if self.sine != 0.0 {
            y += self.sine * (TAU * phase).sin();
        }
        y
    }

    /// Slope per period.
    #[inline]
    fn slope(&self, phase: f32) -> f32 {
        2.0 * self.saw
            + self.triangle * if phase < 0.5 { -4.0 } else { 4.0 }
            + if self.sine == 0.0 { 0.0 } else { self.sine * TAU * (TAU * phase).cos() }
    }
}

/// Most copies of an oscillator in a layer.
pub const VOICES: usize = 7;

/// One oscillator of any [`Kind`].
#[derive(Debug, Clone, Copy, Default)]
pub struct Oscillator {
    phase: f32,
    /// The modulator, or the oscillator that resets this one.
    other: f32,
    back: f32,
    /// The last restart was a reset at this height and slope step, not the wave's own.
    reset: Option<(f32, f32)>,
}

/// What an oscillator needs for one sample. `dt` is frequency / rate.
#[derive(Debug, Clone, Copy)]
pub struct Drive {
    pub dt: f32,
    pub mix: Mix,
    /// Synced frequency against that of the note; 1 = no sync.
    pub sync: f32,
    pub ratio: f32,
    pub index: f32,
    pub feedback: f32,
}

impl Oscillator {
    pub fn start(&mut self, phase: f32) {
        *self = Self { phase, other: phase, ..Self::default() };
    }

    #[inline]
    pub fn tick(&mut self, kind: Kind, d: &Drive) -> f32 {
        match kind {
            Kind::Wave if d.sync > 1.0 => self.synced(d),
            Kind::Wave => self.wave(d),
            Kind::Fm => {
                // Overtones reach about index + 2 modulator steps: stay below what folds back.
                let step = d.dt * d.ratio;
                let index = d.index.min(((0.7 - d.dt) / step.max(1e-6) - 2.0).max(0.0));
                self.back = (TAU * self.other + d.feedback * self.back).sin();
                let y = (TAU * self.phase + index * self.back).sin();
                self.phase = wrap(self.phase + d.dt);
                self.other = wrap(self.other + step);
                y
            }
            Kind::Glow => {
                let step = d.dt * d.ratio;
                // The spectrum falls like a bell curve, sqrt(index) steps wide.
                let k = d.index.min(((0.7 - d.dt) / (4.0 * step.max(1e-6))).max(0.0).powi(2));
                let y = (k * ((TAU * self.other).cos() - 1.0)).exp() * (TAU * self.phase).cos();
                self.phase = wrap(self.phase + d.dt);
                self.other = wrap(self.other + step);
                y * (1.0 + 4.0 * PI * k).sqrt().sqrt()
            }
            Kind::Off | Kind::Noise => 0.0,
        }
    }

    #[inline]
    fn wave(&mut self, d: &Drive) -> f32 {
        let (p, dt, m) = (self.phase, d.dt, &d.mix);
        let mut y = m.drawn(p);
        // Samples since the nearest turn of the wave, and since its other edge.
        let since = |edge: f32| unit(p - edge);
        let near = 1.0001 * dt;
        let turn = since(0.0);
        if turn.abs() < near {
            let turn = turn / dt;
            if turn.abs() < 1.0 {
                y += (m.pulse - m.saw) * blep(turn) - 4.0 * m.triangle * dt * blamp(turn);
            }
        }
        if m.pulse != 0.0 {
            let edge = since(m.width);
            if edge.abs() < near {
                y -= m.pulse * blep(edge / dt);
            }
        }
        if m.triangle != 0.0 {
            let corner = since(0.5);
            if corner.abs() < near {
                y += 4.0 * m.triangle * dt * blamp(corner / dt);
            }
        }
        self.phase = wrap(p + dt);
        y
    }

    /// The wave runs `sync` times as fast and starts again with every period of the note.
    #[inline]
    fn synced(&mut self, d: &Drive) -> f32 {
        let (p, dt, m) = (self.phase, d.dt * d.sync, &d.mix);
        let mut y = m.drawn(p);
        let after = p / dt;
        // Its own jumps. The one at the start is replaced by that of the reset, if this was one.
        let own = |edge: f32| unit(p - edge) / dt;
        let to_reset = (1.0 - self.other) / d.dt;
        let cut = to_reset < 1.0;
        let turn = own(0.0);
        match self.reset {
            Some((height, slope)) if after < 1.0 => {
                y += 0.5 * height * blep(after) + 0.5 * slope * dt * blamp(after);
            }
            // A turn that lies behind the coming reset does not happen.
            _ if turn >= 0.0 || !cut || -turn < to_reset => {
                y += (m.pulse - m.saw) * blep(turn) - 4.0 * m.triangle * dt * blamp(turn);
            }
            _ => {}
        }
        let edge = own(m.width);
        if m.pulse != 0.0 && (edge >= 0.0 || !cut || -edge < to_reset) {
            y -= m.pulse * blep(edge);
        }
        let corner = own(0.5);
        if m.triangle != 0.0 && (corner >= 0.0 || !cut || -corner < to_reset) {
            y += 4.0 * m.triangle * dt * blamp(corner);
        }
        self.other += d.dt;
        self.phase = wrap(p + dt);
        if p + dt >= 1.0 {
            self.reset = None;
        }
        if cut {
            let end = wrap(p + to_reset * dt);
            let step = (m.drawn(0.0) - m.drawn(end), m.slope(0.0) - m.slope(end));
            y += 0.5 * step.0 * blep(-to_reset) + 0.5 * step.1 * dt * blamp(-to_reset);
            self.reset = Some(step);
            self.other = (self.other - 1.0).clamp(0.0, 0.999_999);
            self.phase = wrap((1.0 - to_reset) * dt);
        }
        y
    }
}

/// `t` (-1..1) moved by whole turns to -0.5..0.5.
#[inline]
fn unit(t: f32) -> f32 {
    let t = if t < 0.0 { t + 1.0 } else { t };
    if t > 0.5 {
        t - 1.0
    } else {
        t
    }
}

#[inline]
fn wrap(phase: f32) -> f32 {
    phase - phase.floor()
}

/// Saturation shared by the layers, without the folding that a sampled tanh has: the mean of the
/// curve between two samples instead of its value at one (antiderivative antialiasing).
#[derive(Debug, Clone, Default)]
pub struct Saturator {
    x: f32,
    f: f32,
}

/// ln cosh, whose slope is tanh.
#[inline]
fn ln_cosh(x: f32) -> f32 {
    let a = x.abs();
    a + (-2.0 * a).exp().ln_1p() - std::f32::consts::LN_2
}

impl Saturator {
    /// At rest with this bias.
    pub fn at(bias: f32) -> Self {
        Self { x: bias, f: ln_cosh(bias) }
    }

    /// `gain` 0 is clean. The level of a tone of ordinary strength (0.5) stays.
    #[inline]
    pub fn tick(&mut self, input: f32, gain: f32, bias: f32, level: f32) -> f32 {
        let x = gain * input + bias;
        let f = ln_cosh(x);
        let d = x - self.x;
        let mean = if d.abs() > 0.02 { (f - self.f) / d } else { (0.5 * (x + self.x)).tanh() };
        (self.x, self.f) = (x, f);
        (mean - bias.tanh()) * level
    }

    /// The factor [`Saturator::tick`] takes as `level`.
    pub fn level(gain: f32, bias: f32) -> f32 {
        let at = |x: f32| (gain * x + bias).tanh();
        1.0 / (at(0.5) - at(-0.5)).max(1e-9)
    }
}

const HALF_TAPS: usize = 24;

/// Halves the sample rate. Passes 20 kHz and stops what would fold below it.
#[derive(Debug, Clone)]
pub struct Halver {
    taps: [f32; HALF_TAPS],
    /// Every other input, twice in a row so that the newest [`HALF_TAPS`] always lie together.
    odd: [f32; 2 * HALF_TAPS],
    even: [f32; HALF_TAPS],
    at: usize,
}

impl Halver {
    pub fn new() -> Self {
        // A windowed sinc of which only the odd taps differ from zero.
        let taps: [f32; HALF_TAPS] = std::array::from_fn(|i| {
            let n = 2.0 * i as f32 - (HALF_TAPS as f32 - 1.0);
            let r = n / HALF_TAPS as f32;
            (PI * n / 2.0).sin() / (PI * n) * bessel(8.0 * (1.0 - r * r).sqrt()) / bessel(8.0)
        });
        // The middle tap passes half; the others must add up to the other half.
        let sum: f32 = taps.iter().sum();
        Self { taps: taps.map(|t| t * 0.5 / sum), odd: [0.0; 2 * HALF_TAPS], even: [0.0; HALF_TAPS], at: 0 }
    }

    pub fn reset(&mut self) {
        *self = Self { taps: self.taps, odd: [0.0; 2 * HALF_TAPS], even: [0.0; HALF_TAPS], at: 0 };
    }

    /// Takes two samples and gives one.
    #[inline]
    pub fn tick(&mut self, first: f32, second: f32) -> f32 {
        self.odd[self.at] = second;
        self.odd[self.at + HALF_TAPS] = second;
        self.even[self.at] = first;
        self.at = (self.at + 1) % HALF_TAPS;
        // Oldest first. The middle of the filter lies between the two middle odd samples.
        let window = &self.odd[self.at..self.at + HALF_TAPS];
        let mut sums = Four::of(0.0);
        for (x, t) in window.chunks_exact(Four::LANES).zip(self.taps.chunks_exact(Four::LANES)) {
            sums = sums + Four::load([x[0], x[1], x[2], x[3]]) * Four::load([t[0], t[1], t[2], t[3]]);
        }
        let sums = sums.store();
        let sum = (sums[0] + sums[1]) + (sums[2] + sums[3]);
        sum + 0.5 * self.even[(self.at + HALF_TAPS / 2) % HALF_TAPS]
    }
}

/// Modified Bessel function of order 0, for the window.
fn bessel(x: f32) -> f32 {
    let (mut sum, mut term) = (1.0f32, 1.0f32);
    for n in 1..30 {
        term *= (x / (2.0 * n as f32)).powi(2);
        sum += term;
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 96_000.0;

    /// Amplitude of the sine at `hz` in `x`, through a Blackman window.
    fn tone_amplitude(x: &[f32], hz: f32, rate: f32) -> f32 {
        let n = x.len() as f64;
        let (mut re, mut im, mut all) = (0.0f64, 0.0f64, 0.0f64);
        for (i, v) in x.iter().enumerate() {
            let t = std::f64::consts::TAU * i as f64;
            let w = 0.42 - 0.5 * (t / n).cos() + 0.08 * (2.0 * t / n).cos();
            let (s, c) = (t * f64::from(hz) / f64::from(rate)).sin_cos();
            (re, im, all) = (re + w * c * f64::from(*v), im + w * s * f64::from(*v), all + w);
        }
        (2.0 * re.hypot(im) / all) as f32
    }

    impl Ladder {
        /// The outputs after the second and the fourth stage.
        fn tick(&mut self, input: f32, g: f32, k: f32) -> (f32, f32) {
            self.tick_rounds(input, g, k, LADDER_ROUNDS)
        }

        fn tick_rounds(&mut self, input: f32, g: f32, k: f32, rounds: usize) -> (f32, f32) {
            ladder_step(&mut self.s, &mut self.v, input, g, k, rounds);
            (self.v[2], self.v[4])
        }
    }

    fn sine(hz: f32, amp: f32) -> impl Iterator<Item = f32> {
        let step = std::f64::consts::TAU * f64::from(hz) / f64::from(SR);
        (0..SR as usize / 2).map(move |i| amp * (step * i as f64).sin() as f32)
    }

    fn drive(dt: f32) -> Drive {
        Drive { dt, mix: Mix { width: 0.5, ..Mix::default() }, sync: 1.0, ratio: 1.0, index: 0.0, feedback: 0.0 }
    }

    /// What lies between the harmonics, against the whole, in dB.
    fn folded_db(kind: Kind, hz: f32, d: Drive) -> f32 {
        let mut osc = Oscillator::default();
        osc.start(0.1);
        let x: Vec<f32> = (0..48_000).map(|_| osc.tick(kind, &d)).collect();
        let x = &x[24_000..];
        let total = x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32;
        // Frequencies that harmonics fold to land between them, unless the rate is a multiple.
        let mut worst = 0.0f32;
        let mut f = hz * 0.5;
        while f < 18_000.0 {
            for part in [-0.21f32, 0.0, 0.17] {
                worst = worst.max(tone_amplitude(x, f + part * hz, SR));
            }
            f += hz;
        }
        20.0 * (worst / total.sqrt()).max(1e-9).log10()
    }

    #[test]
    fn tanh_fraction_is_tanh() {
        for i in -400..400 {
            let x = i as f32 * 0.05 + 0.001;
            let (over, under) = tanh_fraction(x);
            assert!((over / under - x.tanh() / x).abs() < 1e-4, "{x}: {} {}", over / under, x.tanh() / x);
        }
    }

    #[test]
    fn ladder_falls_24_db_per_octave_and_its_second_stage_12() {
        let level = |hz: f32, four: bool| {
            let (mut f, g) = (Ladder::default(), warp(500.0, SR));
            let y: Vec<f32> = sine(hz, 0.01)
                .map(|x| {
                    let (two, all) = f.tick(x, g, 0.0);
                    if four {
                        all
                    } else {
                        two
                    }
                })
                .collect();
            20.0 * (tone_amplitude(&y[24_000..], hz, SR) / 0.01).log10()
        };
        assert!(level(50.0, true).abs() < 0.3);
        assert!((level(4000.0, true) - level(8000.0, true) - 24.0).abs() < 1.5);
        assert!((level(4000.0, false) - level(8000.0, false) - 12.0).abs() < 1.0);
    }

    #[test]
    fn ladder_sings_at_its_cutoff_above_four_and_not_below() {
        let after = |k: f32, hz: f32| {
            let (mut f, g) = (Ladder::default(), warp(hz, SR));
            let y: Vec<f32> = (0..96_000).map(|i| f.tick(if i < 100 { 0.5 } else { 0.0 }, g, k).1).collect();
            let y = &y[48_000..];
            let turns = y.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
            (y.iter().fold(0.0f32, |m, v| m.max(v.abs())), turns as f32 * SR / y.len() as f32)
        };
        for hz in [200.0, 1000.0, 5000.0] {
            assert!(after(3.7, hz).0 < 1e-3, "{hz}");
            let (peak, sung) = after(4.4, hz);
            assert!(peak > 0.1 && peak < 3.0 && (sung / hz - 1.0).abs() < 0.03, "{hz}: {peak} {sung}");
        }
    }

    /// Three rounds against forty: the search has arrived where it matters.
    #[test]
    fn ladder_search_arrives() {
        for (hz, cutoff, amp, k) in [(110.0, 900.0, 1.0, 3.0), (440.0, 3000.0, 4.0, 3.5), (880.0, 9000.0, 2.0, 2.0)] {
            let (mut a, mut b) = (Ladder::default(), Ladder::default());
            let g = warp(cutoff, SR);
            let (mut off, mut all) = (0.0f32, 0.0f32);
            for i in 0..20_000 {
                let x = amp * (2.0 * (hz * i as f32 / SR).fract() - 1.0);
                let (y, z) = (a.tick(x, g, k).1, b.tick_rounds(x, g, k, 40).1);
                off += (y - z).powi(2);
                all += z * z;
            }
            let db = 10.0 * (off / all).log10();
            assert!(db < -60.0, "{hz} Hz through {cutoff} Hz: {db} dB");
        }
    }

    /// Three that run together against each by itself, over blocks, with other settings each.
    #[test]
    fn ladders_give_the_same_together_as_alone() {
        const N: usize = 32;
        let settings = [(110.0, 900.0, 3.0, true), (440.0, 9000.0, 4.1, true), (311.0, 2500.0, 0.5, false)];
        for count in 1..=settings.len() {
            let mut grouped = vec![Ladder::default(); count];
            let mut alone = grouped.clone();
            let mut heard = 0.0f32;
            for block in 0..200 {
                let mut signals = [[0.0f32; N]; 3];
                let mut expected = signals;
                let (mut g, mut k) = ([[0.0f32; N]; 3], [[0.0f32; N]; 3]);
                for (lane, &(hz, cutoff, resonance, four)) in settings[..count].iter().enumerate() {
                    for j in 0..N {
                        let at = (block * N + j) as f32;
                        g[lane][j] = warp(cutoff * (1.0 + 0.3 * (at * 0.001).sin()), SR);
                        k[lane][j] = resonance;
                        signals[lane][j] = 3.0 * (2.0 * (hz * at / SR).fract() - 1.0);
                        let (two, all) = alone[lane].tick(signals[lane][j], g[lane][j], k[lane][j]);
                        expected[lane][j] = if four { all } else { two };
                        heard = heard.max(expected[lane][j].abs());
                    }
                }
                let mut blocks: Vec<_> = grouped
                    .iter_mut()
                    .zip(&mut signals)
                    .zip(g.iter().zip(&k))
                    .zip(&settings)
                    .map(|(((ladder, signal), (g, k)), s)| Some(LadderBlock { ladder, signal, g, k, four: s.3 }))
                    .collect();
                ladders(&mut blocks);
                assert_eq!(signals, expected, "block {block} of {count}");
            }
            assert!(heard > 0.1);
        }
    }

    /// A sample that is no number does not stay in the filter.
    #[test]
    fn ladder_forgets_what_is_no_number() {
        let (mut f, g) = (Ladder::default(), warp(1000.0, SR));
        f.tick(f32::NAN, g, 3.0);
        assert!((0..100).all(|i| f.tick((i as f32 * 0.1).sin(), g, 3.0).1.is_finite()));
    }

    #[test]
    fn waves_have_little_between_their_harmonics() {
        let hz = 1397.0;
        let of = |mix| Drive { mix, ..drive(hz / SR) };
        for (name, mix, limit) in [
            ("saw", Mix { saw: 1.0, width: 0.5, ..Mix::default() }, -58.0),
            ("pulse", Mix { pulse: 1.0, width: 0.3, ..Mix::default() }, -58.0),
            ("triangle", Mix { triangle: 1.0, width: 0.5, ..Mix::default() }, -75.0),
        ] {
            let db = folded_db(Kind::Wave, hz, of(mix));
            assert!(db < limit, "{name}: {db}");
        }
        for sync in [1.37, 2.6, 4.9] {
            for mix in [Mix { saw: 1.0, width: 0.5, ..Mix::default() }, Mix { sine: 1.0, width: 0.5, ..Mix::default() }]
            {
                let db = folded_db(Kind::Wave, hz, Drive { sync, ..of(mix) });
                assert!(db < -48.0, "sync {sync}: {db}");
            }
        }
        for (kind, index) in [(Kind::Fm, 4.0), (Kind::Glow, 60.0)] {
            let db = folded_db(kind, hz, Drive { index, ..drive(hz / SR) });
            assert!(db < -60.0, "{kind:?}: {db}");
        }
    }

    #[test]
    fn waves_have_no_offset_and_glow_keeps_its_loudness() {
        for mix in [
            Mix { saw: 1.0, width: 0.5, ..Mix::default() },
            Mix { pulse: 1.0, width: 0.15, ..Mix::default() },
            Mix { triangle: 1.0, width: 0.5, ..Mix::default() },
        ] {
            let mut osc = Oscillator::default();
            let n = 96_000;
            let mean =
                (0..n).map(|_| osc.tick(Kind::Wave, &Drive { mix, ..drive(441.3 / SR) })).sum::<f32>() / n as f32;
            assert!(mean.abs() < 0.01, "{mix:?}: {mean}");
        }
        let rms = |index: f32| {
            let mut osc = Oscillator::default();
            let d = Drive { index, ..drive(220.0 / SR) };
            ((0..96_000).map(|_| osc.tick(Kind::Glow, &d).powi(2)).sum::<f32>() / 96_000.0).sqrt()
        };
        for index in [0.5, 3.0, 20.0, 80.0] {
            let db = 20.0 * (rms(index) / rms(0.0)).log10();
            // With the modulator in step with the carrier the two add up to 3 dB more.
            assert!((-0.5..3.1).contains(&db), "{index}: {db}");
        }
    }

    #[test]
    fn halver_passes_what_is_heard_and_stops_what_folds() {
        let level = |hz: f32| {
            let mut h = Halver::new();
            let x: Vec<f32> = sine(hz, 1.0).collect();
            let y: Vec<f32> = x.chunks_exact(2).map(|p| h.tick(p[0], p[1])).collect();
            let y = &y[2000..];
            10.0 * (2.0 * y.iter().map(|v| v * v).sum::<f32>() / y.len() as f32).max(1e-12).log10()
        };
        for hz in [100.0, 5000.0, 15_000.0, 19_000.0] {
            assert!(level(hz).abs() < 0.1, "{hz}: {}", level(hz));
        }
        for hz in [29_500.0, 35_000.0, 45_000.0] {
            assert!(level(hz) < -70.0, "{hz}: {}", level(hz));
        }
    }

    #[test]
    fn drive_is_clean_at_nothing_and_folds_little() {
        let mut d = Saturator::default();
        let level = Saturator::level(1e-3, 0.0);
        let y: Vec<f32> = sine(100.0, 0.5).map(|x| d.tick(x, 1e-3, 0.0, level)).collect();
        assert!((tone_amplitude(&y[4800..], 100.0, SR) - 0.5).abs() < 0.01);
        let (mut d, level) = (Saturator::default(), Saturator::level(8.0, 0.0));
        let y: Vec<f32> = sine(5000.0, 0.8).map(|x| d.tick(x, 8.0, 0.0, level)).collect();
        // The 17th and 19th harmonic, 85 and 95 kHz, would fold to 11 and 1 kHz.
        for hz in [1000.0, 11_000.0] {
            assert!(tone_amplitude(&y[4800..], hz, SR) < 0.003, "{hz}");
        }
    }
}
