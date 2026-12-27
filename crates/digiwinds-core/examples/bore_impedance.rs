//! Linear input impedance seen by the exciter (reed or lips) of a waveguide instrument, for one
//! note: prints the bore fundamental, the played partial and frequency, and every peak of |Z|
//! above 0.3 between 30 Hz and 4000 Hz (`ratio:magnitude`, then Hz).
//!
//! ```text
//! cargo run --release -p digiwinds-core --example bore_impedance -- <instrument> <midi note> [--set field=value]…
//! ```
use std::f64::consts::{PI, TAU};

use digiwinds_core::instrument::waveguide::{brass_fingering, cup_cone_main_delay, Exciter};
use digiwinds_core::instrument::{wg_profile_by_id, WgProfile};
use digiwinds_core::synth::midi_hz;

const SR: f64 = 48_000.0;
const APEX_LOSS: f64 = 0.98;
const F_MIN: f64 = 30.0;
const F_MAX: f64 = 4000.0;
const STEPS: usize = 60_000;
const MIN_PEAK: f64 = 0.3;

#[derive(Clone, Copy)]
struct C {
    re: f64,
    im: f64,
}

impl C {
    fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }

    fn polar(r: f64, theta: f64) -> Self {
        let (s, c) = theta.sin_cos();
        Self { re: r * c, im: r * s }
    }

    fn abs(self) -> f64 {
        self.re.hypot(self.im)
    }

    fn arg(self) -> f64 {
        self.im.atan2(self.re)
    }

    fn add(self, o: Self) -> Self {
        Self { re: self.re + o.re, im: self.im + o.im }
    }

    fn sub(self, o: Self) -> Self {
        Self { re: self.re - o.re, im: self.im - o.im }
    }

    fn mul(self, o: Self) -> Self {
        Self { re: self.re * o.re - self.im * o.im, im: self.re * o.im + self.im * o.re }
    }

    fn div(self, o: Self) -> Self {
        let d = o.re * o.re + o.im * o.im;
        Self { re: (self.re * o.re + self.im * o.im) / d, im: (self.im * o.re - self.re * o.im) / d }
    }
}

/// One-pole low-pass `H(ω) = (1 − a) / (1 − a·e^{-jω})` with `a = exp(−2π·fc/sr)`.
fn onepole(fc: f64, omega: f64) -> C {
    let a = (-TAU * fc.clamp(1.0, 0.49 * SR) / SR).exp();
    C::new(1.0 - a, 0.0).div(C::new(1.0, 0.0).sub(C::polar(a, -omega)))
}

/// Mouthpiece reflection phase delay at `hz`, matching `cup_phase_delay` in `waveguide/mod.rs`.
fn cup_phase_delay(p: &WgProfile, hz: f64, z: f64) -> f64 {
    if p.cup_hz <= 0.0 || p.cup_z <= 0.0 {
        return 0.0;
    }
    let w = hz / p.cup_hz as f64;
    let (re, im) = (p.cup_r as f64, p.cup_z as f64 * (w - 1.0 / w));
    let phase = C::new(re - z, im).arg() - C::new(re + z, im).arg();
    let phase = (phase + PI).rem_euclid(TAU) - PI;
    -phase / (TAU * hz / SR)
}

fn main() {
    let mut positional = Vec::new();
    let mut overrides = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--set" => overrides.push(args.next().unwrap_or_default()),
            _ => positional.push(arg),
        }
    }
    let (Some(id), Some(note_str)) = (positional.first(), positional.get(1)) else {
        eprintln!("usage: bore_impedance <instrument> <midi note> [--set field=value]…");
        std::process::exit(2);
    };
    let Ok(note) = note_str.parse::<f32>() else {
        eprintln!("invalid midi note {note_str}");
        std::process::exit(2);
    };
    let Some(base) = wg_profile_by_id(id) else {
        eprintln!("unknown instrument {id}");
        std::process::exit(2);
    };
    let mut p = *base;
    for spec in &overrides {
        let Some((field, val)) = spec.split_once('=') else {
            eprintln!("--set expects field=value, got {spec}");
            std::process::exit(2);
        };
        let Ok(v) = val.parse::<f32>() else {
            eprintln!("bad number in --set {spec}");
            std::process::exit(2);
        };
        if let Err(e) = p.set_field(field, v) {
            eprintln!("{e}");
            std::process::exit(2);
        }
    }
    if p.exciter == Exciter::Jet {
        eprintln!("jet instruments are not supported");
        std::process::exit(2);
    }

    let (bore_hz, partial, played_hz) = match p.exciter {
        Exciter::Lips => {
            let (bore_note, partial) = brass_fingering(note, p.pedal_note, p.max_partial);
            let bore_hz = midi_hz(bore_note) as f64;
            (bore_hz, partial as f64, bore_hz * partial as f64)
        }
        _ => {
            let hz = midi_hz(note) as f64;
            (hz, 1.0, hz)
        }
    };

    // Note: in `WaveguideInstrument::control`, `rel` uses `f0 = midi_hz(pitch)` (= `played_hz`).
    let rel = played_hz / midi_hz(p.ref_note) as f64;
    let g = (p.loss as f64).powf(rel.clamp(0.125, 8.0).powf(-0.5));
    let loss_hz = (p.loss_hz as f64).max(2.0 * played_hz);
    let omega_p = TAU * played_hz / SR;
    let h_p = onepole(loss_hz, omega_p);
    let loss_phase_delay = -h_p.mul(h_p).arg() / omega_p;
    let junction_z = if p.apex_hz > 0.0 { 0.5 } else { 1.0 };
    let loss_delay = loss_phase_delay - cup_phase_delay(&p, played_hz, junction_z);

    let period = SR / bore_hz;
    let cone = p.apex_hz > 0.0;
    let (main_delay, apex_delay) = if cone {
        let apex =
            (SR / p.apex_hz as f64).max(p.apex_ratio as f64 * period).min(p.apex_max as f64 * SR / played_hz).max(2.0);
        let damp_delay =
            if p.apex_damp_hz > 0.0 { -onepole(p.apex_damp_hz as f64, omega_p).arg() / omega_p } else { 0.0 };
        let apex_eff = (apex - damp_delay).max(2.0);
        let main = if p.cup_hz > 0.0 && p.cup_z > 0.0 {
            cup_cone_main_delay(
                &p,
                played_hz as f32,
                period as f32,
                apex_eff as f32,
                loss_phase_delay as f32,
                SR as f32,
            ) as f64
        } else {
            period - apex - loss_delay
        };
        (main, apex_eff)
    } else {
        (0.5 * period - loss_delay, 0.0)
    };
    let main_delay = main_delay.max(2.0);

    println!("{} note {note}: bore {bore_hz:.2} Hz, partial {partial:.0}, played {played_hz:.2} Hz", p.id);

    let one = C::new(1.0, 0.0);
    let mag_at = |f: f64| -> f64 {
        let omega = TAU * f / SR;
        let h = onepole(loss_hz, omega);
        let r_m = h.mul(h).mul(C::polar(-g, -omega * main_delay));
        let z_m = one.add(r_m).div(one.sub(r_m));
        let y = if cone {
            let damp = if p.apex_damp_hz > 0.0 { onepole(p.apex_damp_hz as f64, omega) } else { one };
            let r_a = damp.mul(C::polar(-APEX_LOSS, -omega * apex_delay));
            let z_a = one.add(r_a).div(one.sub(r_a));
            one.div(z_m).add(one.div(z_a))
        } else {
            one.div(z_m)
        };
        let z_bore = one.div(y);
        let z_in = if p.cup_hz > 0.0 && p.cup_z > 0.0 {
            let w0 = TAU * p.cup_hz as f64;
            let l = p.cup_z as f64 / w0;
            let c = 1.0 / (p.cup_z as f64 * w0);
            let big_omega = TAU * f;
            let z_t = C::new(p.cup_r as f64, big_omega * l).add(z_bore);
            one.div(C::new(0.0, big_omega * c).add(one.div(z_t)))
        } else {
            z_bore
        };
        z_in.abs()
    };

    let freqs: Vec<f64> = (0..=STEPS).map(|i| F_MIN + (F_MAX - F_MIN) * i as f64 / STEPS as f64).collect();
    let mags: Vec<f64> = freqs.iter().map(|&f| mag_at(f)).collect();

    for i in 1..STEPS {
        if mags[i] > MIN_PEAK && mags[i] > mags[i - 1] && mags[i] >= mags[i + 1] {
            // Parabolic refinement on log|Z| gives sub-step peak frequency and height.
            let (a, b, c) = (mags[i - 1].ln(), mags[i].ln(), mags[i + 1].ln());
            let denom = a - 2.0 * b + c;
            let shift = if denom < 0.0 { (0.5 * (a - c) / denom).clamp(-1.0, 1.0) } else { 0.0 };
            let df = (F_MAX - F_MIN) / STEPS as f64;
            let f_peak = freqs[i] + shift * df;
            let z_peak = (b - 0.25 * (a - c) * shift).exp();
            println!("  {:>6.2}:{:<6.2}  ({f_peak:>7.1} Hz)", f_peak / bore_hz, z_peak);
        }
    }
}
