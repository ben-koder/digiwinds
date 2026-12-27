//! Which registers a note can start in, and how fast each builds up, without playing it.
//!
//! While a sound is still weak, the valve or the jet answers in proportion. The loop is then a linear
//! filter closed on itself, and its poles tell everything: each is a register with a frequency and a
//! growth per second. A note speaks if its own register grows, soon if it grows fast, and by itself if
//! no other one grows faster. The equation holds the very filters, delays and interpolation of the
//! engine (`tick_valve`, `tick_jet`), so nothing in it is fitted.
//!
//! It says nothing about the finished tone, which is no longer weak.

use super::{midi_hz, Exciter, WaveguideInstrument, APEX_LOSS, STEEPEN_PARTIAL, STEEPEN_RATE};
use std::f64::consts::TAU;
use std::ops::{Add, Div, Mul, Sub};

/// One way the tube can sound: its frequency and its growth, as the exponent per second (negative: it
/// dies away).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mode {
    pub hz: f32,
    pub growth: f32,
}

/// The register of the note asked for, and the fastest growing other one.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Registers {
    pub own: Option<Mode>,
    pub rival: Option<Mode>,
}

/// A mode this close to the note is the note's own.
const OWN_CENTS: f64 = 90.0;
/// Other registers are looked for from below the tube's lowest up to this many times the note.
const LOWEST: f64 = 0.45;
const HIGHEST: f64 = 5.2;
/// Between two starts of the search for modes, relative to the tube's lowest.
const SPACING: f64 = 0.25;
/// What the player does has settled after this long.
const SETTLED_S: f32 = 0.3;
const CONTROL_S: f32 = 0.005;

#[derive(Debug, Clone, Copy)]
struct C(f64, f64);

const ONE: C = C(1.0, 0.0);

impl C {
    fn exp(self) -> C {
        let (sin, cos) = self.1.sin_cos();
        C(self.0.exp() * cos, self.0.exp() * sin)
    }
}

impl Add for C {
    type Output = C;
    fn add(self, b: C) -> C {
        C(self.0 + b.0, self.1 + b.1)
    }
}

impl Sub for C {
    type Output = C;
    fn sub(self, b: C) -> C {
        C(self.0 - b.0, self.1 - b.1)
    }
}

impl Mul for C {
    type Output = C;
    fn mul(self, b: C) -> C {
        C(self.0 * b.0 - self.1 * b.1, self.0 * b.1 + self.1 * b.0)
    }
}

impl Div for C {
    type Output = C;
    fn div(self, b: C) -> C {
        let power = b.0 * b.0 + b.1 * b.1;
        C((self.0 * b.0 + self.1 * b.1) / power, (self.1 * b.0 - self.0 * b.1) / power)
    }
}

impl Mul<f64> for C {
    type Output = C;
    fn mul(self, b: f64) -> C {
        C(self.0 * b, self.1 * b)
    }
}

impl WaveguideInstrument {
    /// The registers of a held note at this breath (CC 2), where they are known: not with a register
    /// hole, nor on a string.
    pub fn registers(&mut self, note: u8, breath: u8) -> Option<Registers> {
        if self.profile.vented() || self.profile.exciter == Exciter::Bowed {
            return None;
        }
        self.reset();
        self.perf.midi(0xb0, 2, breath);
        self.perf.midi(0x90, note, 100);
        let n = ((CONTROL_S * self.sr) as usize).max(1);
        for _ in 0..(SETTLED_S / CONTROL_S) as usize {
            let ctl = self.perf.part.tick(n as f32 / self.sr);
            self.cur = self.control(&ctl, n);
        }
        let found = Linear::new(self).registers();
        self.reset();
        Some(found)
    }
}

/// The loop, linearized about its rest under the present pressure.
struct Linear<'a> {
    inst: &'a WaveguideInstrument,
    /// The flow's answer to the displacement of the valve (or the jet's to the air), and to pressure.
    slope: (f64, f64),
    delay: f64,
}

impl<'a> Linear<'a> {
    fn new(inst: &'a WaveguideInstrument) -> Self {
        let mut out = Self { inst, slope: (0.0, 0.0), delay: f64::from(inst.cur.delay) };
        if inst.profile.exciter == Exciter::Jet {
            out.rest_jet();
        } else {
            out.rest_valve();
        }
        out
    }

    fn rest_jet(&mut self) {
        let (p, c) = (&self.inst.profile, &self.inst.cur);
        let (gain, offset, opening) = (f64::from(p.jet_gain), f64::from(p.jet_offset), f64::from(c.opening));
        let speed = f64::from(c.pressure.max(0.0)).sqrt();
        let gain = gain / speed.max(0.05);
        // The jet's own mean flow moves it a little: d = offset − gain·flow(d).
        let d = root(offset - 2.0, offset + 2.0, |d| offset - gain * opening * speed * d.tanh() - d);
        self.slope.0 = opening * speed * (1.0 - d.tanh().powi(2)) * gain;
    }

    fn rest_valve(&mut self) {
        let (p, c) = (&self.inst.profile, &self.inst.cur);
        let (gamma, opening, loss) = (f64::from(c.pressure), f64::from(c.opening), f64::from(c.loss));
        let (stiff, force) =
            if p.valve_stiffness > 0.0 { (f64::from(p.valve_stiffness), opening.max(0.0).sqrt()) } else { (1.0, 1.0) };
        let push = force / stiff * if p.exciter == Exciter::Lips { -1.0 } else { 1.0 };
        // What the tube and the mouthpiece set against a steady flow.
        let tube = if p.apex_hz > 0.0 {
            let apex = f64::from(APEX_LOSS);
            0.5 / (1.0 + loss / (1.0 - loss) + apex / (1.0 - apex))
        } else {
            (1.0 - loss) / (1.0 + loss)
        };
        let steady = tube + if p.cup_hz > 0.0 { f64::from(p.cup_r) } else { 0.0 };
        let double_reed = p.exciter == Exciter::DoubleReed;
        let zeta = f64::from(c.zeta) * opening;
        let height = |u: f64| (f64::from(p.rest_opening) + push * (steady * u - gamma)).max(0.0);
        let width = |h: f64| zeta * if double_reed { h * h.sqrt() } else { h };
        let fall = |u: f64| (gamma - steady * u).max(0.0).sqrt();
        let u = root(0.0, 1e3, |u| width(height(u)) * fall(u) - u);
        let (h, fall) = (height(u), fall(u).max(1e-4));
        let wider = match h {
            h if h <= 0.0 => 0.0,
            h if double_reed => 1.5 * zeta * h.sqrt(),
            _ => zeta,
        };
        self.slope = (wider * fall * push, -width(h) / (2.0 * fall));
        if p.steepen > 0.0 {
            // The steady pressure in the tube shortens the way, as it does in `tick_valve`.
            let tap = tube * u * (1.0 + loss / (1.0 - loss));
            let sr = f64::from(self.inst.sr);
            let length = if p.pedal_note > 0.0 { self.delay * f64::from(midi_hz(p.pedal_note)) / sr } else { 1.0 };
            let high = f64::from(self.inst.partial / STEEPEN_PARTIAL).powi(4);
            self.delay -= f64::from(p.steepen) * length / (1.0 + high) * sr / f64::from(STEEPEN_RATE) * tap;
        }
    }

    /// Zero where e^s, per sample, is a mode of the loop.
    fn balance(&self, s: C) -> C {
        let (i, p, c) = (self.inst, &self.inst.profile, &self.inst.cur);
        let back = (s * -1.0).exp();
        let low_pass = |a: f32| C(1.0 - f64::from(a), 0.0) / (ONE - back * f64::from(a));
        // `Delay::tap`, with its interpolation.
        let tap = |delay: f64| {
            let whole = delay.floor();
            let x = delay - whole;
            let (m1, m2, p1) = (x - 1.0, x - 2.0, x + 1.0);
            let near = s.exp() * (-x * m1 * m2 / 6.0) + C(p1 * m1 * m2 * 0.5, 0.0);
            let far = back * (-p1 * x * m2 * 0.5) + back * back * (p1 * x * m1 / 6.0);
            (s * -whole).exp() * (near + far)
        };
        let bore = low_pass(i.loss_lp[0].a) * low_pass(i.loss_lp[1].a) * tap(self.delay) * f64::from(c.loss);
        if p.exciter == Exciter::Jet {
            let end = if p.stopped_pipe { 1.0 } else { -1.0 };
            let returned = bore * ((ONE - back) / (ONE - back * f64::from(i.loop_dc.pole()))) * end;
            let jet = low_pass(i.jet_lp.a) * tap(f64::from(c.aux)) * s.exp() * self.slope.0;
            return ONE + returned + jet * (back - returned);
        }
        let k = i.valve_k.map(f64::from);
        let valve = (back * k[2]) / (ONE - back * (k[0] * k[2]) + back * back * (k[1] * k[2]));
        let admits = valve * self.slope.0 + C(self.slope.1, 0.0);
        // What comes back to the valve, as a share of the pressure there.
        let share = |r: C| r / (ONE + r);
        let (arrives, z) = if p.apex_hz > 0.0 {
            let damped = if p.apex_damp_hz > 0.0 { low_pass(i.apex_lp.a) } else { ONE };
            (share(bore * -1.0) + share(damped * tap(f64::from(c.aux)) * -f64::from(APEX_LOSS)), 0.5)
        } else {
            (share(bore * -1.0) * 2.0, 1.0)
        };
        if p.cup_hz <= 0.0 {
            return (ONE - arrives) * (1.0 / z) - admits;
        }
        let w = TAU * f64::from(p.cup_hz) / f64::from(i.sr);
        let (cup, throat) = (f64::from(p.cup_z) * w, w / f64::from(p.cup_z));
        let resists = C(1.0 + throat * (z + f64::from(p.cup_r)), 0.0) - back;
        let through = C(throat, 0.0) / (resists + arrives * (throat * z) / (ONE - arrives));
        (ONE - back) * (1.0 / cup) + back * through - admits
    }

    /// The mode that Newton's method reaches from here.
    fn mode_near(&self, hz: f64, growth: f64) -> Option<(f64, f64)> {
        const H: f64 = 1e-7;
        let sr = f64::from(self.inst.sr);
        let mut s = C(growth / sr, TAU * hz / sr);
        for _ in 0..40 {
            let slope = (self.balance(s + C(H, 0.0)) - self.balance(s - C(H, 0.0))) * (0.5 / H);
            let step = self.balance(s) / slope;
            let size = step.0.hypot(step.1);
            if !size.is_finite() {
                return None;
            }
            let most = 0.15 * s.1.abs().max(1e-3);
            s = s - step * (most / size.max(1e-30)).min(1.0);
            if size < 1e-10 {
                return Some((s.1 * sr / TAU, s.0 * sr));
            }
        }
        None
    }

    fn registers(&self) -> Registers {
        let note = f64::from(midi_hz(self.inst.note_pitch));
        let lowest =
            if self.inst.profile.exciter == Exciter::Lips { note / f64::from(self.inst.partial) } else { note };
        let highest = (HIGHEST * note).min(0.4 * f64::from(self.inst.sr));
        let mut out = Registers::default();
        let mut hear = |(hz, growth): (f64, f64)| {
            if !(0.8 * LOWEST * lowest..highest).contains(&hz) {
                return;
            }
            let own = (1200.0 * (hz / note).log2()).abs() < OWN_CENTS;
            let slot = if own { &mut out.own } else { &mut out.rival };
            if slot.is_none_or(|m| growth as f32 > m.growth) {
                *slot = Some(Mode { hz: hz as f32, growth: growth as f32 });
            }
        };
        let count = ((highest / lowest - LOWEST) / SPACING) as usize;
        for k in 0..=count {
            let hz = (LOWEST + SPACING * k as f64) * lowest;
            // From a dying and from a growing start: one of them reaches the modes in between.
            for growth in [-0.02 * hz, 0.3 * hz] {
                self.mode_near(hz, growth).into_iter().for_each(&mut hear);
            }
        }
        out
    }
}

/// Where a falling function crosses zero.
fn root(mut low: f64, mut high: f64, f: impl Fn(f64) -> f64) -> f64 {
    for _ in 0..60 {
        let mid = 0.5 * (low + high);
        if f(mid) > 0.0 {
            low = mid;
        } else {
            high = mid;
        }
    }
    0.5 * (low + high)
}
