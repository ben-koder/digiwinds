//! The synth: up to four layers of oscillator, filter and level, shaped by how the player blows,
//! tongues, slurs and bends. There is no keyboard in it: the breath is the envelope, and what a
//! controller gives beyond it can move everything else ([`Route`]).

mod dsp;
mod effects;
mod four;
mod profile;

use std::f32::consts::SQRT_2;

use crate::instrument::articulation::Phase;
use crate::perform::Control;
use crate::synth::{midi_hz, BreathSmoother, CONTROL_FRAMES};
use dsp::{ladders, warp, Drive, Halver, Ladder, LadderBlock, Mix, Oscillator, Saturator, StateVariable, VOICES};
use effects::{Effects, Mixes};
use profile::{InLayer, InSound, Place, LAYER_TARGETS, SOUND_TARGETS};

pub use profile::{
    Envelope, Filter, Kind, Layer, Lfo, LfoShape, Peak, Route, Source, SynthProfile, Target, LAYERS, ROUTES, SOURCES,
};

const MIDDLE_C: f32 = 60.0;
/// Samples of a control block at the raised rate, at most.
const RAISED: usize = 2 * CONTROL_FRAMES;
/// Above this the output bends towards full scale.
const KNEE: f32 = 0.7;

/// A value that goes in a straight line through each block.
#[derive(Debug, Clone, Copy, Default)]
struct Ramp {
    now: f32,
    step: f32,
}

impl Ramp {
    fn to(&mut self, target: f32, n: usize) {
        self.step = (target - self.now) / n as f32;
    }

    fn jump(&mut self, target: f32) {
        *self = Self { now: target, step: 0.0 };
    }

    #[inline]
    fn next(&mut self) -> f32 {
        self.now += self.step;
        self.now
    }
}

#[derive(Debug, Clone, Default)]
struct EnvelopeState {
    value: f32,
    rising: bool,
    since: f32,
}

#[derive(Debug, Clone, Default)]
struct LfoState {
    phase: f32,
    /// The random values around the present one.
    points: [f32; 4],
}

/// Slow wandering around 0, mostly within -1..1.
#[derive(Debug, Clone, Default)]
struct Wander {
    near: f32,
    value: f32,
}

/// A layer's block on its way from the oscillators to the sum. The ladders come in between, all
/// layers' at once.
#[derive(Clone, Copy)]
struct Work {
    x: [[f32; RAISED]; 2],
    /// The ladder's cutoff, feedback, and what its output is divided by.
    g: [f32; RAISED],
    k: [f32; RAISED],
    shape: [f32; RAISED],
    /// How far the highpass goes in a sample, if there is one.
    low: Option<f32>,
    /// Left and right differ.
    wide: bool,
}

#[derive(Debug, Clone, Default)]
struct LayerState {
    voices: [Oscillator; VOICES],
    ladder: [Ladder; 2],
    clean: [StateVariable; 2],
    /// Removes the offset of modified FM, and is the layer's highpass.
    low: [f32; 2],
    gain: [Ramp; 2],
    cutoff: Ramp,
    dt: Ramp,
    k: Ramp,
    filter_gain: Ramp,
    index: Ramp,
    mix: Mix,
    pitch_drift: Wander,
    level_drift: Wander,
    /// Nothing has sounded since the start: values jump instead of gliding there.
    fresh: bool,
}

#[derive(Debug)]
pub struct SynthInstrument {
    p: SynthProfile,
    rate: f32,
    /// Samples made per sample given: 2 below 80 kHz.
    raise: usize,
    routes: usize,
    pub bypass_fx: bool,

    breath: BreathSmoother,
    calm_breath: f32,
    amp: f32,
    pitch: f32,
    glide_s: f32,
    scoop: f32,
    /// Seconds since the last slur, and its semitones.
    slur: (f32, f32),
    calm_bend: f32,
    vibrato_depth: f32,
    since_attack: f32,
    random: f32,
    env: [EnvelopeState; 2],
    lfo: [LfoState; 2],
    /// Octaves by which routes changed the LFO rates in the last block.
    lfo_rate: [f32; 2],
    layers: [LayerState; LAYERS],
    body: [[StateVariable; 2]; 3],
    drive: [Saturator; 2],
    drive_gain: Ramp,
    drive_bias: Ramp,
    drive_level: Ramp,
    out_gain: Ramp,
    halver: [Halver; 2],
    effects: Effects,
    seed: u32,
}

impl SynthInstrument {
    pub fn new(sample_rate: f32, profile: &SynthProfile) -> Self {
        let rate = sample_rate.max(1.0);
        let mut p = *profile;
        // The used routes first, so that the others cost nothing.
        let mut routes = 0;
        for i in 0..ROUTES {
            if p.routes[i].is_used() {
                p.routes.swap(routes, i);
                routes += 1;
            }
        }
        let mut synth = Self {
            p,
            rate,
            raise: if rate < 80_000.0 { 2 } else { 1 },
            routes,
            bypass_fx: false,
            breath: BreathSmoother::default(),
            calm_breath: 0.0,
            amp: 0.0,
            pitch: MIDDLE_C,
            glide_s: 0.0,
            scoop: 0.0,
            slur: (1e3, 0.0),
            calm_bend: 0.0,
            vibrato_depth: 0.0,
            since_attack: 1e3,
            random: 0.0,
            env: Default::default(),
            lfo: Default::default(),
            lfo_rate: [0.0; 2],
            layers: Default::default(),
            body: Default::default(),
            drive: Default::default(),
            drive_gain: Ramp::default(),
            drive_bias: Ramp::default(),
            drive_level: Ramp::default(),
            out_gain: Ramp::default(),
            halver: [Halver::new(), Halver::new()],
            effects: Effects::new(rate),
            seed: 0x2545_f491,
        };
        synth.clear();
        synth
    }

    /// Silence, tails included. The same playing sounds the same afterwards.
    pub fn clear(&mut self) {
        self.breath.reset();
        (self.calm_breath, self.amp, self.pitch, self.glide_s) = (0.0, 0.0, MIDDLE_C, 0.0);
        (self.scoop, self.slur, self.calm_bend, self.vibrato_depth) = (0.0, (1e3, 0.0), 0.0, 0.0);
        (self.since_attack, self.random, self.seed) = (1e3, 0.0, 0x2545_f491);
        self.env = Default::default();
        self.lfo = Default::default();
        self.lfo_rate = [0.0; 2];
        self.layers = Default::default();
        for layer in 0..LAYERS {
            self.layers[layer].fresh = true;
            for voice in 0..VOICES {
                // Copies that start together would sound as one, louder.
                let phase = if voice == 0 { 0.0 } else { 0.5 + 0.5 * self.noise() };
                self.layers[layer].voices[voice].start(phase.clamp(0.0, 0.999));
            }
        }
        self.body = Default::default();
        self.drive = Default::default();
        (self.drive_gain, self.drive_bias) = (Ramp::default(), Ramp::default());
        (self.drive_level, self.out_gain) = (Ramp::default(), Ramp::default());
        for h in &mut self.halver {
            h.reset();
        }
        self.effects.reset();
    }

    pub fn render_block(&mut self, ctl: &Control, left: &mut [f32], right: &mut [f32]) {
        let n = left.len().min(right.len()).min(CONTROL_FRAMES);
        if n == 0 {
            return;
        }
        let (left, right) = (&mut left[..n], &mut right[..n]);
        let block_s = n as f32 / self.rate;
        let sources = self.sources(ctl, block_s);
        let (sound, layers) = self.routed(&sources);
        let pitch = self.pitch_now(ctl, block_s);
        self.lfo_rate = [sound[InSound::Lfo1Rate as usize], sound[InSound::Lfo2Rate as usize]];

        let raised = n * self.raise;
        let mut works = [None; LAYERS];
        for (i, (moved, work)) in layers.iter().zip(&mut works).enumerate() {
            if self.p.layers[i].kind != Kind::Off {
                *work = self.layer(i, moved, pitch + sound[InSound::Pitch as usize], block_s, raised);
            }
        }
        let mut bus = [[0.0f32; RAISED]; 2];
        self.filtered(&mut works, raised, &mut bus);
        self.together(&sound, raised, &mut bus);
        for (side, out) in [&mut *left, &mut *right].into_iter().enumerate() {
            for (i, y) in out.iter_mut().enumerate() {
                *y = match self.raise {
                    2 => self.halver[side].tick(bus[side][2 * i], bus[side][2 * i + 1]),
                    _ => bus[side][i],
                };
            }
        }
        if !self.bypass_fx {
            let mix = |own: f32, target: InSound| (own + sound[target as usize]).clamp(0.0, 1.0);
            let mixes = Mixes {
                chorus: mix(self.p.chorus_mix, InSound::Chorus),
                delay: mix(self.p.delay_mix, InSound::Delay),
                hall: mix(self.p.hall_mix, InSound::Hall),
            };
            self.effects.process(&self.p, mixes, left, right);
        }
        for y in left.iter_mut().chain(right.iter_mut()) {
            *y = limit(*y);
        }
    }

    /// -1..1.
    #[inline]
    fn noise(&mut self) -> f32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        self.seed as i32 as f32 / 2_147_483_648.0
    }

    /// Everything a route can start from, now.
    fn sources(&mut self, ctl: &Control, block_s: f32) -> [f32; SOURCES] {
        let attacked = ctl.triggers.rising;
        let slurred = ctl.triggers.legato && ctl.gate;
        let breath = self.breath.advance(ctl.breath, 1, 1.0 / block_s) / 127.0;
        self.calm_breath += (breath - self.calm_breath) * follow(block_s, 0.07);
        if attacked {
            // The attack is the tongue's, not an accent within a note.
            self.calm_breath = self.calm_breath.max(breath);
            self.since_attack = 0.0;
            self.random = self.noise();
            self.scoop = self.p.scoop_cents;
        } else {
            self.since_attack += block_s;
        }
        if ctl.art.phase == Phase::Attack {
            self.calm_breath = self.calm_breath.max(breath);
        }
        let push = (4.0 * (breath - self.calm_breath)).clamp(0.0, 1.0);

        self.slur.0 += block_s;
        if slurred {
            self.slur = (0.0, f32::from(ctl.art.interval));
        }
        let slur = (-self.slur.0 / ms(self.p.slur_ms)).exp();

        let bend = ctl.bend_semitones(self.p.bend_range);
        self.calm_bend += (bend - self.calm_bend) * follow(block_s, 0.12);
        let vibrato = (bend - self.calm_bend).clamp(-1.0, 1.0);
        let tau = if vibrato.abs() > self.vibrato_depth { 0.01 } else { 0.18 };
        self.vibrato_depth += (vibrato.abs() - self.vibrato_depth) * follow(block_s, tau);

        // The breath carries the level; a slur dips it like the short gap between two fingerings.
        let target = if ctl.gate { breath.powf(self.p.loudness_exp) } else { 0.0 };
        let time = if target > self.amp { self.p.attack_ms } else { self.p.release_ms };
        self.amp += (target - self.amp) * follow(block_s, ms(time) / 3.0);

        for i in 0..2 {
            self.envelope(i, ctl, attacked, slurred, block_s);
            self.lfo_step(i, block_s);
        }
        let mut out = [0.0; SOURCES];
        for (source, value) in [
            (Source::Breath, breath),
            (Source::Push, push),
            (Source::Tongue, ctl.art.strength),
            (Source::Slur, slur),
            (Source::Leap, slur * self.slur.1 / 12.0),
            (Source::Bend, ctl.bend),
            (Source::Vibrato, vibrato),
            (Source::VibratoDepth, self.vibrato_depth),
            (Source::Modulation, ctl.modulation),
            (Source::Pressure, ctl.pressure),
            (Source::Key, (self.pitch - MIDDLE_C) / 12.0),
            (Source::Env1, self.env[0].value),
            (Source::Env2, self.env[1].value),
            (Source::Lfo1, self.lfo_value(0)),
            (Source::Lfo2, self.lfo_value(1)),
            (Source::Random, self.random),
        ] {
            out[source.index()] = value;
        }
        out
    }

    fn envelope(&mut self, i: usize, ctl: &Control, attacked: bool, slurred: bool, block_s: f32) {
        let (p, e) = (&self.p.env[i], &mut self.env[i]);
        e.since += block_s;
        if attacked {
            (e.rising, e.since) = (true, 0.0);
        } else if slurred && p.slur > e.value {
            e.value = p.slur;
        }
        // Whether the note was tongued shows only while it starts; the height follows until then.
        let height = 1.0 - p.tongue + p.tongue * ctl.art.strength;
        if !ctl.gate {
            e.rising = false;
            e.value -= e.value * follow(block_s, ms(p.release_ms) / 3.0);
        } else if e.rising {
            e.value += (height * 1.02 - e.value) * follow(block_s, ms(p.attack_ms) / 3.0);
            e.rising = e.since < ms(p.attack_ms) || (e.value < 0.9 * height && e.since < 0.06);
        } else {
            e.value += (p.sustain * height - e.value) * follow(block_s, ms(p.decay_ms) / 3.0);
        }
    }

    fn lfo_step(&mut self, i: usize, block_s: f32) {
        let hz = (self.p.lfo[i].rate_hz * self.lfo_rate[i].exp2()).min(200.0);
        self.lfo[i].phase += hz * block_s;
        if self.lfo[i].phase >= 1.0 {
            self.lfo[i].phase = self.lfo[i].phase.fract();
            let next = self.noise();
            self.lfo[i].points.rotate_left(1);
            self.lfo[i].points[3] = next;
        }
    }

    fn lfo_value(&self, i: usize) -> f32 {
        let (p, s) = (&self.p.lfo[i], &self.lfo[i]);
        let t = s.phase;
        let value = match p.shape {
            LfoShape::Sine => (std::f32::consts::TAU * t).sin(),
            LfoShape::Triangle => 1.0 - 4.0 * ((t + 0.25).fract() - 0.5).abs(),
            LfoShape::Saw => 2.0 * t - 1.0,
            LfoShape::Square => {
                if t < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
            LfoShape::Wander => {
                // A cubic through the random points.
                let [a, b, c, d] = s.points;
                b + 0.5 * t * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a)))
            }
            LfoShape::Steps => s.points[1],
        };
        let since = self.since_attack - ms(p.delay_ms);
        if p.delay_ms + p.fade_ms <= 0.0 {
            return value;
        }
        value * (since / ms(p.fade_ms)).clamp(0.0, 1.0)
    }

    /// What all routes add up to, for the sound and for each layer.
    fn routed(&self, sources: &[f32; SOURCES]) -> ([f32; SOUND_TARGETS], [[f32; LAYER_TARGETS]; LAYERS]) {
        let (mut sound, mut layers) = ([0.0; SOUND_TARGETS], [[0.0; LAYER_TARGETS]; LAYERS]);
        for route in &self.p.routes[..self.routes] {
            let x = sources[route.from.index()];
            let size = ((x.abs() - route.threshold) / (1.0 - route.threshold).max(1e-3)).max(0.0);
            let bent = if route.curve == 1.0 { size } else { size.powf(route.curve) };
            let via = if route.via == Source::None { 1.0 } else { sources[route.via.index()] };
            let add = route.amount * bent.copysign(x) * via;
            match route.to.place() {
                Place::Sound(i) => sound[i] += add,
                Place::Layer(Some(l), i) => layers[l][i] += add,
                Place::Layer(None, i) => layers.iter_mut().for_each(|l| l[i] += add),
            }
        }
        (sound, layers)
    }

    /// The note in semitones: gliding from slur to slur, scooped at the start, and bent.
    fn pitch_now(&mut self, ctl: &Control, block_s: f32) -> f32 {
        if ctl.triggers.rising && ctl.glide_s <= 0.0 {
            self.pitch = ctl.pitch;
        } else if ctl.triggers.legato {
            let octaves = (ctl.pitch - self.pitch).abs() / 12.0;
            self.glide_s = ms(self.p.glide_ms + self.p.leap_glide_ms * octaves) / 3.0;
        }
        self.pitch += (ctl.pitch - self.pitch) * follow(block_s, self.glide_s.max(ctl.glide_s));
        self.scoop -= self.scoop * follow(block_s, ms(self.p.scoop_ms) / 3.0);
        self.pitch + 0.01 * self.scoop + ctl.bend_semitones(self.p.bend_range)
    }

    fn wander(&mut self, i: usize, block_s: f32) -> (f32, f32) {
        // Noise through two slow filters; the factor makes its usual size 1/2 at any block length.
        let kick = (0.7 / block_s).sqrt();
        let (a, b) = (self.noise() * kick, self.noise() * kick);
        let layer = &mut self.layers[i];
        for (w, x) in [(&mut layer.pitch_drift, a), (&mut layer.level_drift, b)] {
            w.near += (x - w.near) * follow(block_s, 0.35);
            w.value += (w.near - w.value) * follow(block_s, 0.12);
        }
        (layer.pitch_drift.value, layer.level_drift.value)
    }

    /// A layer up to its ladder, if it has one. `None` if it is silent.
    fn layer(&mut self, i: usize, moved: &[f32; LAYER_TARGETS], pitch: f32, block_s: f32, n: usize) -> Option<Work> {
        let p = self.p.layers[i];
        let rate = self.rate * self.raise as f32;
        let by = |target: InLayer| moved[target as usize];
        let (drift, sway) = self.wander(i, block_s);

        let note = pitch + p.semitones + 0.01 * (p.cents + drift * self.p.drift_cents) + by(InLayer::Pitch);
        let dt = (midi_hz(note) / rate).clamp(1e-6, 0.4);
        // The dip has the shape t e^-t: it starts and ends without a corner.
        let dip = {
            let t = self.slur.0 / (ms(self.p.slur_ms) / 3.0);
            let depth = self.p.slur_dip + self.p.leap_dip * (self.slur.1.abs() / 12.0).min(1.0);
            1.0 - (depth * t * (1.0 - t).exp()).clamp(0.0, 1.0)
        };
        let level = (p.level + by(InLayer::Level)).clamp(0.0, 4.0) * self.amp * dip * db(sway * self.p.drift_db);
        let pan = (p.pan + by(InLayer::Pan)).clamp(-1.0, 1.0);
        let angle = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
        let gains = [level * angle.cos() * std::f32::consts::SQRT_2, level * angle.sin() * std::f32::consts::SQRT_2];
        let octaves = p.key_track * (pitch - MIDDLE_C) / 12.0 + by(InLayer::Cutoff);
        let cutoff = warp((p.cutoff_hz * octaves.exp2()).clamp(20.0, 20_000.0), rate);
        let resonance = (p.resonance + by(InLayer::Resonance)).clamp(0.0, 1.05);
        let k = match p.filter {
            Filter::Ladder24 | Filter::Ladder12 => 4.2 * resonance,
            // From no resonance to a Q of 30.
            _ => 1.0 / (0.6 * 50f32.powf(resonance)),
        };
        let filter_gain = db((p.filter_drive_db + by(InLayer::Drive)).clamp(-24.0, 48.0));
        let highpass = (p.highpass_hz * by(InLayer::Highpass).exp2()).clamp(0.0, 8000.0);
        let low = 1.0 - (-std::f32::consts::TAU * highpass.max(6.0) / rate).exp();
        let has_low = highpass > 0.0 || p.kind == Kind::Glow;

        let mix = Mix {
            saw: p.saw + by(InLayer::Saw),
            pulse: p.pulse + by(InLayer::Pulse),
            triangle: p.triangle + by(InLayer::Triangle),
            sine: p.sine + by(InLayer::Sine),
            width: (p.width + by(InLayer::Width)).clamp(0.02, 0.98),
        };
        let mix = Mix { saw: mix.saw.max(0.0), pulse: mix.pulse.max(0.0), ..mix };
        let mix = Mix { triangle: mix.triangle.max(0.0), sine: mix.sine.max(0.0), ..mix };
        let sync = p.sync_semitones + by(InLayer::Sync);
        let voices = usize::from(p.voices).clamp(1, VOICES);
        let detune = (p.detune_cents + by(InLayer::Detune)).clamp(-200.0, 200.0) / 1200.0;
        let mut each = [(1.0f32, 0.0f32, 0.0f32); VOICES];
        // The copy in the middle is the note itself; the others can be softer, so that they never cancel it.
        let place = |v: usize| if voices == 1 { 0.0 } else { 2.0 * v as f32 / (voices - 1) as f32 - 1.0 };
        let main = (voices - 1) / 2;
        let share = 1.0 / (1.0 + (voices - 1) as f32 * p.blend * p.blend).sqrt();
        for (v, (tune, l, r)) in each[..voices].iter_mut().enumerate() {
            // Evenly over the width, but for a little: equal steps would beat in step.
            let at = place(v);
            let uneven = at * (0.9 + 0.1 * at * at) - (1.0 - p.blend) * place(main);
            let share = if v == main { share } else { share * p.blend };
            *tune = (detune * uneven).exp2();
            let side = p.spread * if v % 2 == 0 { at } else { -at };
            let angle = (side + 1.0) * std::f32::consts::FRAC_PI_4;
            (*l, *r) = match p.spread > 0.0 {
                true => (share * angle.cos() * SQRT_2, share * angle.sin() * SQRT_2),
                false => (share, share),
            };
        }
        let wide = voices > 1 && p.spread > 0.0;

        let mut noises = [0.0f32; RAISED];
        if p.kind == Kind::Noise {
            for x in &mut noises[..n] {
                *x = self.noise();
            }
        }
        let index = (p.fm_index + by(InLayer::Index)).max(0.0);
        let s = &mut self.layers[i];
        if s.fresh {
            s.fresh = false;
            (s.dt, s.cutoff) = (Ramp { now: dt, step: 0.0 }, Ramp { now: cutoff, step: 0.0 });
            s.k.jump(k);
            s.filter_gain.jump(filter_gain);
            s.index.jump(index);
            s.mix = mix;
        }
        if level < 1e-7 && s.gain.iter().all(|g| g.now < 1e-7) {
            // Silent: move on without sounding.
            s.dt.jump(dt);
            s.cutoff.jump(cutoff);
            s.k.jump(k);
            s.filter_gain.jump(filter_gain);
            s.index.jump(index);
            s.mix = mix;
            return None;
        }
        s.dt.to(dt, n);
        s.cutoff.to(cutoff, n);
        s.k.to(k, n);
        s.filter_gain.to(filter_gain, n);
        s.index.to(index, n);
        let from = s.mix;
        s.mix = mix;
        s.gain[0].to(gains[0], n);
        s.gain[1].to(gains[1], n);
        let highest = 0.45 / each[..voices].iter().fold(1.0f32, |m, v| m.max(v.0));
        let synced = if sync > 0.0 { (sync / 12.0).exp2() } else { 1.0 };
        let ladder = matches!(p.filter, Filter::Ladder24 | Filter::Ladder12);
        let mut work = Work {
            x: [[0.0; RAISED]; 2],
            g: [0.0; RAISED],
            k: [0.0; RAISED],
            shape: [1.0; RAISED],
            low: has_low.then_some(low),
            wide,
        };
        // What a ladder's output is divided by at the last gain it had.
        let mut shaped = (f32::NAN, 1.0f32);
        for (j, &noise) in noises.iter().enumerate().take(n) {
            let dt = s.dt.next().min(highest);
            let (index, mix) = (s.index.next(), from.towards(&mix, (j + 1) as f32 / n as f32));
            let mut x = [0.0f32; 2];
            if p.kind == Kind::Noise {
                x[0] = noise;
            } else {
                for (osc, &(tune, l, r)) in s.voices.iter_mut().zip(&each[..voices]) {
                    let dt = dt * tune;
                    let up = if sync > 0.0 { synced.min(0.45 / dt) } else { 1.0 };
                    let drive = Drive { dt, mix, sync: up, ratio: p.fm_ratio, index, feedback: p.fm_feedback };
                    let y = osc.tick(p.kind, &drive);
                    if wide {
                        x[0] += l * y;
                        x[1] += r * y;
                    } else {
                        x[0] += l * y;
                    }
                }
            }
            let (g, k, gain) = (s.cutoff.next(), s.k.next(), s.filter_gain.next());
            if ladder {
                if gain != shaped.0 {
                    shaped = (gain, 0.7 * gain.max(1.0).powf(0.8) * gain.min(1.0));
                }
                (work.g[j], work.k[j], work.shape[j]) = (g, k, shaped.1);
            }
            for (side, x) in x.into_iter().enumerate().take(if wide { 2 } else { 1 }) {
                work.x[side][j] = match p.filter {
                    Filter::Off => x,
                    // Half of what the resonance takes from the bass is given back.
                    Filter::Ladder24 | Filter::Ladder12 => 0.7 * gain * x * (1.0 + 0.5 * k),
                    clean => {
                        let (low, band, high) = s.clean[side].tick(x * gain, g, k);
                        match clean {
                            Filter::LowPass => low,
                            Filter::BandPass => band * k,
                            _ => high,
                        }
                    }
                };
            }
        }
        Some(work)
    }

    /// The ladders of all layers side by side, then each layer's highpass and level.
    fn filtered(&mut self, works: &mut [Option<Work>; LAYERS], n: usize, bus: &mut [[f32; RAISED]; 2]) {
        let mut blocks = [const { None }; 2 * LAYERS];
        let mut count = 0;
        for ((p, state), work) in self.p.layers.iter().zip(&mut self.layers).zip(works.iter_mut()) {
            let (Some(Work { x, g, k, wide, .. }), Filter::Ladder24 | Filter::Ladder12) = (work, p.filter) else {
                continue;
            };
            let sides = if *wide { 2 } else { 1 };
            for (ladder, x) in state.ladder.iter_mut().zip(x).take(sides) {
                let four = p.filter == Filter::Ladder24;
                blocks[count] = Some(LadderBlock { ladder, signal: &mut x[..n], g: &g[..n], k: &k[..n], four });
                count += 1;
            }
        }
        ladders(&mut blocks[..count]);
        for (s, work) in self.layers.iter_mut().zip(works) {
            let Some(work) = work else { continue };
            for (x, memory) in work.x.iter_mut().zip(&mut s.low).take(if work.wide { 2 } else { 1 }) {
                x[..n].iter_mut().zip(&work.shape).for_each(|(x, shape)| *x /= shape);
                if let Some(low) = work.low {
                    for x in &mut x[..n] {
                        *memory += (*x - *memory) * low;
                        *x -= *memory;
                    }
                }
            }
            let sides = [&work.x[0], if work.wide { &work.x[1] } else { &work.x[0] }];
            for ((bus, gain), x) in bus.iter_mut().zip(&mut s.gain).zip(sides) {
                bus[..n].iter_mut().zip(x).for_each(|(y, x)| *y += gain.next() * x);
            }
        }
    }

    /// Body, drive and level of the sum of the layers.
    fn together(&mut self, sound: &[f32; SOUND_TARGETS], n: usize, bus: &mut [[f32; RAISED]; 2]) {
        let rate = self.rate * self.raise as f32;
        let morph = (self.p.morph + sound[InSound::Morph as usize]).clamp(0.0, 1.0);
        for (peak, filters) in self.p.body.iter().zip(&mut self.body) {
            if peak.db == 0.0 {
                continue;
            }
            let hz = peak.hz * (peak.to_hz / peak.hz).powf(morph);
            let a = 10f32.powf(peak.db / 40.0);
            let q = 0.5 / (0.5 * std::f32::consts::LN_2 * peak.octaves).sinh();
            let (g, k) = (warp(hz, rate), 1.0 / (q * a));
            for (filter, x) in filters.iter_mut().zip(bus.iter_mut()) {
                for x in &mut x[..n] {
                    let (_, band, _) = filter.tick(*x, g, k);
                    *x += k * (a * a - 1.0) * band;
                }
            }
        }

        let drive_db = (self.p.drive_db + sound[InSound::Drive as usize]).clamp(0.0, 48.0);
        let gain = db(drive_db) - 1.0;
        let bias = (self.p.bias + sound[InSound::Bias as usize]).clamp(-2.0, 2.0);
        if drive_db > 0.0 || self.drive_gain.now > 1e-3 {
            let gain = gain.max(1e-3);
            self.drive_gain.to(gain, n);
            self.drive_bias.to(bias, n);
            if self.drive_level.now == 0.0 {
                self.drive_gain.jump(gain);
                self.drive_bias.jump(bias);
                self.drive_level.jump(Saturator::level(gain, bias));
                self.drive = [Saturator::at(bias), Saturator::at(bias)];
            }
            // The level goes with the inverse of the gain, so it is that which goes in a line.
            self.drive_level.now = 1.0 / self.drive_level.now;
            self.drive_level.to(1.0 / Saturator::level(gain, bias), n);
            for j in 0..n {
                let (gain, bias) = (self.drive_gain.next(), self.drive_bias.next());
                let level = 1.0 / self.drive_level.next();
                for (drive, x) in self.drive.iter_mut().zip(bus.iter_mut()) {
                    x[j] = drive.tick(x[j], gain, bias, level);
                }
            }
            self.drive_level.now = 1.0 / self.drive_level.now;
        } else {
            self.drive_level.jump(0.0);
        }

        let level = self.p.gain * db(sound[InSound::Level as usize].clamp(-60.0, 24.0));
        self.out_gain.to(level, n);
        let [left, right] = bus;
        for (l, r) in left[..n].iter_mut().zip(&mut right[..n]) {
            let gain = self.out_gain.next();
            *l *= gain;
            *r *= gain;
        }
    }
}

fn ms(value: f32) -> f32 {
    (0.001 * value).max(1e-5)
}

fn db(value: f32) -> f32 {
    10f32.powf(value / 20.0)
}

/// Share of the way to go in `step` seconds with time constant `tau`.
fn follow(step: f32, tau: f32) -> f32 {
    1.0 - (-step / tau.max(1e-6)).exp()
}

/// Leaves ordinary levels alone and never reaches full scale.
#[inline]
fn limit(x: f32) -> f32 {
    let over = x.abs() - KNEE;
    if over <= 0.0 {
        x
    } else {
        (KNEE + (1.0 - KNEE) * (over / (1.0 - KNEE)).tanh()).min(0.999).copysign(x)
    }
}

#[cfg(test)]
mod tests;
