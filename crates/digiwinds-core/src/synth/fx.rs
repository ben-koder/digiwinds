//! Shared stereo effects: EWI4000s-compatible core (chorus, delay, reverb) plus
//! DigiWinds `[DW+]` extensions (FDN stereo room, ping-pong delay, warm drive, tilt tone).
//!
//! All buffers are allocated in `new`; `reset` only zeroes them.

use crate::ewi::patch::EwiPatch;
use crate::instrument::room::Room;

use super::filter::flush;
use super::limiter::Limiter;

/// How the shared [`FxRack`] interacts with the active engine's built-in effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FxMode {
    /// Use each engine / EWI patch's own built-in effects.
    #[default]
    Default,
    /// Bypass EWI patch effects and the shared rack (clean dry signal for A/B comparison).
    Dry,
    /// Apply the shared [`FxParams`] rack across whichever engine is active (bypassing EWI's
    /// internal FX to avoid double-processing).
    Custom,
}

impl FxMode {
    pub const ALL: [FxMode; 3] = [FxMode::Default, FxMode::Dry, FxMode::Custom];

    pub fn label(self) -> &'static str {
        match self {
            FxMode::Default => "Sound's own",
            FxMode::Dry => "Dry",
            FxMode::Custom => "Custom",
        }
    }
}

/// Plain-data shared effects settings (Copy, no heap — safe to send to the audio thread).
///
/// The EWI-compatible subset uses `0..=127` so it maps 1:1 to/from [`EwiPatch`].
/// Fields marked `[DW+]` are DigiWinds extensions beyond EWI4000s hardware.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FxParams {
    pub mode: FxMode,
    // --- EWI4000s-compatible core ---
    pub chorus_on: bool,
    pub chorus_rate: u8,
    pub chorus_depth: u8,
    pub chorus_wet: u8,
    pub chorus_feedback: u8,
    pub delay_level: u8,
    pub delay_time: u8,
    pub delay_feedback: u8,
    pub delay_damp: u8,
    pub reverb_level: u8,
    pub reverb_time: u8,
    pub reverb_damp: u8,
    pub reverb_density: u8,
    // --- [DW+] extensions (non-hardware) ---
    /// Stereo ping-pong cross-feedback for delay (`0..=127`).
    pub delay_ping_pong: u8,
    /// High-quality 4-line FDN stereo room ambience (`0..=127`).
    pub room_mix: u8,
    /// Warm analog-style soft saturation (`0..=127`).
    pub drive: u8,
    /// Tilt EQ (`-64..=63`, 0 = flat, negative = warmer, positive = brighter).
    pub tone: i8,
}

impl Default for FxParams {
    fn default() -> Self {
        Self {
            mode: FxMode::Default,
            chorus_on: false,
            chorus_rate: 28,
            chorus_depth: 42,
            chorus_wet: 58,
            chorus_feedback: 16,
            delay_level: 0,
            delay_time: 48,
            delay_feedback: 36,
            delay_damp: 64,
            reverb_level: 36,
            reverb_time: 52,
            reverb_damp: 62,
            reverb_density: 84,
            delay_ping_pong: 0,
            room_mix: 32,
            drive: 0,
            tone: 0,
        }
    }
}

impl FxParams {
    /// The one of [`FX_PRESETS`] that sounds like this, if any: only a custom rack listens to its
    /// numbers.
    pub fn preset(&self) -> Option<&'static FxPreset> {
        FX_PRESETS.iter().find(|p| p.params == *self || (p.params.mode == self.mode && self.mode != FxMode::Custom))
    }

    /// Extract the EWI4000s-compatible effects from a hardware patch (extensions off).
    pub fn from_ewi_patch(patch: &EwiPatch) -> Self {
        Self {
            mode: FxMode::Custom,
            chorus_on: patch.chorus_switch > 0,
            chorus_rate: patch.chorus_lfo_freq.min(127),
            chorus_depth: ((patch.chorus_mod_lev1 as u16 + patch.chorus_mod_lev2 as u16) / 2).min(127) as u8,
            chorus_wet: ((patch.chorus_wet_lev1 as u16 + patch.chorus_wet_lev2 as u16) / 2).min(127) as u8,
            chorus_feedback: patch.chorus_feedback.min(127),
            delay_level: patch.delay_level.min(127),
            delay_time: patch.delay_time.min(127),
            delay_feedback: patch.delay_feedback.min(127),
            delay_damp: patch.delay_damp.min(127),
            reverb_level: patch.reverb_level.min(127),
            reverb_time: patch.reverb_time.min(127),
            reverb_damp: patch.reverb_damp.min(127),
            reverb_density: patch.reverb_density.min(127),
            delay_ping_pong: 0,
            room_mix: 0,
            drive: 0,
            tone: 0,
        }
    }

    /// Write the EWI4000s-compatible core back into a hardware patch for SysEx export.
    pub fn apply_to_ewi_patch(&self, patch: &mut EwiPatch) {
        patch.chorus_switch = u8::from(self.chorus_on);
        patch.chorus_lfo_freq = self.chorus_rate.min(127);
        patch.chorus_mod_lev1 = self.chorus_depth.min(127);
        patch.chorus_mod_lev2 = self.chorus_depth.min(127);
        patch.chorus_wet_lev1 = self.chorus_wet.min(127);
        patch.chorus_wet_lev2 = self.chorus_wet.min(127);
        patch.chorus_feedback = self.chorus_feedback.min(127);
        patch.chorus_dry_level = 127;
        patch.delay_level = self.delay_level.min(127);
        patch.delay_time = self.delay_time.min(127);
        patch.delay_feedback = self.delay_feedback.min(127);
        patch.delay_damp = self.delay_damp.min(127);
        patch.delay_dry = 127;
        patch.reverb_level = self.reverb_level.min(127);
        patch.reverb_time = self.reverb_time.min(127);
        patch.reverb_damp = self.reverb_damp.min(127);
        patch.reverb_density = self.reverb_density.min(127);
        patch.reverb_dry = 127;
    }

    /// True if any `[DW+]` non-EWI-hardware effect is active.
    pub fn has_extensions(&self) -> bool {
        self.delay_ping_pong > 0 || self.room_mix > 0 || self.drive > 0 || self.tone != 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FxPreset {
    pub name: &'static str,
    pub params: FxParams,
}

pub const FX_PRESETS: &[FxPreset] = &[
    FxPreset {
        name: "Sound's own",
        params: FxParams {
            mode: FxMode::Default,
            chorus_on: false,
            chorus_rate: 28,
            chorus_depth: 42,
            chorus_wet: 58,
            chorus_feedback: 16,
            delay_level: 0,
            delay_time: 48,
            delay_feedback: 36,
            delay_damp: 64,
            reverb_level: 36,
            reverb_time: 52,
            reverb_damp: 62,
            reverb_density: 84,
            delay_ping_pong: 0,
            room_mix: 32,
            drive: 0,
            tone: 0,
        },
    },
    FxPreset {
        name: "Dry",
        params: FxParams {
            mode: FxMode::Dry,
            chorus_on: false,
            chorus_rate: 0,
            chorus_depth: 0,
            chorus_wet: 0,
            chorus_feedback: 0,
            delay_level: 0,
            delay_time: 0,
            delay_feedback: 0,
            delay_damp: 0,
            reverb_level: 0,
            reverb_time: 0,
            reverb_damp: 0,
            reverb_density: 0,
            delay_ping_pong: 0,
            room_mix: 0,
            drive: 0,
            tone: 0,
        },
    },
    FxPreset {
        name: "Studio room",
        params: FxParams {
            mode: FxMode::Custom,
            chorus_on: false,
            chorus_rate: 24,
            chorus_depth: 36,
            chorus_wet: 48,
            chorus_feedback: 12,
            delay_level: 0,
            delay_time: 42,
            delay_feedback: 30,
            delay_damp: 64,
            reverb_level: 0,
            reverb_time: 40,
            reverb_damp: 64,
            reverb_density: 80,
            delay_ping_pong: 0,
            room_mix: 42,
            drive: 0,
            tone: 0,
        },
    },
    FxPreset {
        name: "Jazz club",
        params: FxParams {
            mode: FxMode::Custom,
            chorus_on: false,
            chorus_rate: 22,
            chorus_depth: 32,
            chorus_wet: 40,
            chorus_feedback: 10,
            delay_level: 14,
            delay_time: 36,
            delay_feedback: 22,
            delay_damp: 88,
            reverb_level: 28,
            reverb_time: 54,
            reverb_damp: 78,
            reverb_density: 92,
            delay_ping_pong: 28,
            room_mix: 46,
            drive: 18,
            tone: -8,
        },
    },
    FxPreset {
        name: "Lush chorus and hall",
        params: FxParams {
            mode: FxMode::Custom,
            chorus_on: true,
            chorus_rate: 26,
            chorus_depth: 52,
            chorus_wet: 64,
            chorus_feedback: 22,
            delay_level: 0,
            delay_time: 54,
            delay_feedback: 34,
            delay_damp: 70,
            reverb_level: 54,
            reverb_time: 72,
            reverb_damp: 64,
            reverb_density: 96,
            delay_ping_pong: 0,
            room_mix: 0,
            drive: 0,
            tone: 0,
        },
    },
    FxPreset {
        name: "Ping-pong echo",
        params: FxParams {
            mode: FxMode::Custom,
            chorus_on: true,
            chorus_rate: 20,
            chorus_depth: 38,
            chorus_wet: 44,
            chorus_feedback: 16,
            delay_level: 44,
            delay_time: 58,
            delay_feedback: 48,
            delay_damp: 74,
            reverb_level: 32,
            reverb_time: 58,
            reverb_damp: 68,
            reverb_density: 88,
            delay_ping_pong: 96,
            room_mix: 26,
            drive: 0,
            tone: 4,
        },
    },
    FxPreset {
        name: "Ambient cathedral",
        params: FxParams {
            mode: FxMode::Custom,
            chorus_on: true,
            chorus_rate: 16,
            chorus_depth: 48,
            chorus_wet: 52,
            chorus_feedback: 20,
            delay_level: 34,
            delay_time: 72,
            delay_feedback: 52,
            delay_damp: 84,
            reverb_level: 78,
            reverb_time: 98,
            reverb_damp: 58,
            reverb_density: 112,
            delay_ping_pong: 72,
            room_mix: 58,
            drive: 12,
            tone: -4,
        },
    },
];

const CHORUS_MAX_S: f32 = 0.05;
const DELAY_MAX_S: f32 = 1.0;
const COMB_S: [f32; 4] = [0.0253, 0.0269, 0.0290, 0.0307];
const ALLPASS_S: [f32; 2] = [0.0051, 0.0077];

#[derive(Debug, Clone)]
struct DelayLine {
    buf: Vec<f32>,
    idx: usize,
}

impl DelayLine {
    fn new(len: usize) -> Self {
        Self { buf: vec![0.0; len.max(4)], idx: 0 }
    }

    fn clear(&mut self) {
        self.buf.fill(0.0);
        self.idx = 0;
    }

    #[inline]
    fn write(&mut self, sample: f32) {
        self.buf[self.idx] = flush(sample);
        self.idx += 1;
        if self.idx == self.buf.len() {
            self.idx = 0;
        }
    }

    /// Linear-interpolated read, `delay` samples behind the next write.
    #[inline]
    fn read(&self, delay: f32) -> f32 {
        let len = self.buf.len();
        let d = delay.clamp(1.0, (len - 2) as f32);
        let whole = d as usize;
        let frac = d - whole as f32;
        let i0 = (self.idx + len - whole) % len;
        let i1 = (i0 + len - 1) % len;
        self.buf[i0] + (self.buf[i1] - self.buf[i0]) * frac
    }
}

#[derive(Debug, Clone)]
struct Comb {
    line: DelayLine,
    lp: f32,
}

impl Comb {
    #[inline]
    fn tick(&mut self, input: f32, feedback: f32, damp: f32) -> f32 {
        let len = self.line.buf.len();
        let y = self.line.buf[self.line.idx % len];
        self.lp = flush(y + (self.lp - y) * damp);
        self.line.write(input + self.lp * feedback);
        y
    }
}

#[derive(Debug, Clone)]
struct Allpass {
    line: DelayLine,
}

impl Allpass {
    #[inline]
    fn tick(&mut self, input: f32) -> f32 {
        let len = self.line.buf.len();
        let buffered = self.line.buf[self.line.idx % len];
        self.line.write(input + buffered * 0.5);
        buffered - input
    }
}

#[derive(Debug, Clone)]
pub struct Fx {
    sample_rate: f32,
    chorus: DelayLine,
    chorus_r: DelayLine,
    chorus_lfo: f32,
    delay: DelayLine,
    delay_r: DelayLine,
    delay_lp: f32,
    delay_lp_r: f32,
    combs: [Comb; 4],
    allpasses: [Allpass; 2],
    allpasses_r: [Allpass; 2],
}

impl Fx {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sample_rate.max(1.0);
        let samples = |s: f32| (s * sr) as usize;
        let comb = |s: f32| Comb { line: DelayLine::new(samples(s)), lp: 0.0 };
        let allpass = |s: f32| Allpass { line: DelayLine::new(samples(s)) };
        Self {
            sample_rate: sr,
            chorus: DelayLine::new(samples(CHORUS_MAX_S)),
            chorus_r: DelayLine::new(samples(CHORUS_MAX_S)),
            chorus_lfo: 0.0,
            delay: DelayLine::new(samples(DELAY_MAX_S)),
            delay_r: DelayLine::new(samples(DELAY_MAX_S)),
            delay_lp: 0.0,
            delay_lp_r: 0.0,
            combs: COMB_S.map(comb),
            allpasses: ALLPASS_S.map(allpass),
            allpasses_r: [0.0059, 0.0083].map(allpass),
        }
    }

    pub fn reset(&mut self) {
        self.chorus.clear();
        self.chorus_r.clear();
        self.chorus_lfo = 0.0;
        self.delay.clear();
        self.delay_r.clear();
        self.delay_lp = 0.0;
        self.delay_lp_r = 0.0;
        for comb in &mut self.combs {
            comb.line.clear();
            comb.lp = 0.0;
        }
        for ap in &mut self.allpasses {
            ap.line.clear();
        }
        for ap in &mut self.allpasses_r {
            ap.line.clear();
        }
    }

    #[inline]
    pub fn tick(&mut self, input: f32, patch: &EwiPatch) -> f32 {
        let mut y = input;
        if patch.chorus_switch > 0 {
            y = self.chorus_tick(y, patch);
        }
        if patch.delay_level > 0 {
            y = self.delay_tick(y, patch);
        }
        if patch.reverb_level > 0 {
            y = self.reverb_tick(y, patch);
        }
        y
    }

    /// True stereo FX: opposite-phase dual chorus taps, stereo / ping-pong delay, and
    /// decorrelated stereo reverb.
    #[inline]
    pub fn tick_stereo(&mut self, mut l: f32, mut r: f32, patch: &EwiPatch, ping_pong: f32) -> (f32, f32) {
        if patch.chorus_switch > 0 {
            (l, r) = self.chorus_tick_stereo(l, r, patch);
        }
        if patch.delay_level > 0 {
            (l, r) = self.delay_tick_stereo(l, r, patch, ping_pong);
        }
        if patch.reverb_level > 0 {
            (l, r) = self.reverb_tick_stereo(l, r, patch);
        }
        (l, r)
    }

    fn chorus_tick_stereo(&mut self, l: f32, r: f32, patch: &EwiPatch) -> (f32, f32) {
        let sr = self.sample_rate;
        let lfo_hz = 0.1 + (patch.chorus_lfo_freq as f32 / 127.0) * 4.0;
        self.chorus_lfo += lfo_hz / sr;
        if self.chorus_lfo >= 1.0 {
            self.chorus_lfo -= 1.0;
        }
        let lfo = (self.chorus_lfo * std::f32::consts::TAU).sin();
        let base1 = 0.004 + (patch.chorus_delay1 as f32 / 127.0) * 0.018;
        let base2 = 0.006 + (patch.chorus_delay2 as f32 / 127.0) * 0.018;
        let mod1 = (patch.chorus_mod_lev1 as f32 / 127.0) * 0.003;
        let mod2 = (patch.chorus_mod_lev2 as f32 / 127.0) * 0.003;
        let t1 = self.chorus.read((base1 + lfo * mod1) * sr);
        let t2 = self.chorus_r.read((base2 - lfo * mod2) * sr);
        let fb = (patch.chorus_feedback as f32 / 127.0) * 0.35;
        self.chorus.write(l + t1 * fb);
        self.chorus_r.write(r + t2 * fb);
        let wet1 = patch.chorus_wet_lev1 as f32 / 127.0;
        let wet2 = patch.chorus_wet_lev2 as f32 / 127.0;
        let dry = patch.chorus_dry_level as f32 / 127.0;
        (l * dry + (t1 * 0.82 + t2 * 0.18) * wet1 * 0.65, r * dry + (t2 * 0.82 + t1 * 0.18) * wet2 * 0.65)
    }

    fn delay_tick_stereo(&mut self, l: f32, r: f32, patch: &EwiPatch, ping_pong: f32) -> (f32, f32) {
        let time = 0.02 + (patch.delay_time as f32 / 127.0) * 0.75;
        let dl = self.delay.read(time * self.sample_rate);
        let dr = self.delay_r.read((time * 1.015) * self.sample_rate);
        let damp = patch.delay_damp as f32 / 127.0;
        self.delay_lp = flush(dl + (self.delay_lp - dl) * damp * 0.9);
        self.delay_lp_r = flush(dr + (self.delay_lp_r - dr) * damp * 0.9);
        let fb = (patch.delay_feedback as f32 / 127.0) * 0.85;
        let pp = ping_pong.clamp(0.0, 1.0);
        let in_l = l * (1.0 - 0.35 * pp);
        let in_r = r * (1.0 - 0.65 * pp);
        let fb_l = self.delay_lp * (1.0 - pp) + self.delay_lp_r * pp;
        let fb_r = self.delay_lp_r * (1.0 - pp) + (self.delay_lp + l * 0.5 * pp) * pp;
        self.delay.write(in_l + fb_l * fb);
        self.delay_r.write(in_r + fb_r * fb);
        let dry = patch.delay_dry as f32 / 127.0;
        let wet = patch.delay_level as f32 / 127.0;
        (l * dry + dl * wet, r * dry + dr * wet)
    }

    fn reverb_tick_stereo(&mut self, l: f32, r: f32, patch: &EwiPatch) -> (f32, f32) {
        let fb = 0.6 + (patch.reverb_time as f32 / 127.0) * 0.36;
        let damp = 0.05 + (patch.reverb_damp as f32 / 127.0) * 0.5;
        let dens = 0.4 + (patch.reverb_density as f32 / 127.0) * 0.6;
        let mono = 0.5 * (l + r);
        let c0 = self.combs[0].tick(mono, fb, damp);
        let c1 = self.combs[1].tick(mono, fb, damp);
        let c2 = self.combs[2].tick(mono, fb, damp);
        let c3 = self.combs[3].tick(mono, fb, damp);
        let mut wl = ((c0 + c2) + 0.35 * (c1 - c3)) * 0.32 * dens;
        let mut wr = ((c1 + c3) + 0.35 * (c2 - c0)) * 0.32 * dens;
        for ap in &mut self.allpasses {
            wl = ap.tick(wl);
        }
        for ap in &mut self.allpasses_r {
            wr = ap.tick(wr);
        }
        let dry = patch.reverb_dry as f32 / 127.0;
        let wet = patch.reverb_level as f32 / 127.0 * 0.4;
        (l * dry + wl * wet, r * dry + wr * wet)
    }

    /// Stereo tick driven by [`FxParams`] (used by the shared [`FxRack`]).
    #[inline]
    pub fn tick_stereo_params(&mut self, mut l: f32, mut r: f32, p: &FxParams) -> (f32, f32) {
        if p.chorus_on && p.chorus_wet > 0 {
            let sr = self.sample_rate;
            let lfo_hz = 0.1 + (p.chorus_rate as f32 / 127.0) * 4.0;
            self.chorus_lfo += lfo_hz / sr;
            if self.chorus_lfo >= 1.0 {
                self.chorus_lfo -= 1.0;
            }
            let lfo = (self.chorus_lfo * std::f32::consts::TAU).sin();
            let mod_s = (p.chorus_depth as f32 / 127.0) * 0.003;
            let t1 = self.chorus.read((0.009 + lfo * mod_s) * sr);
            let t2 = self.chorus_r.read((0.012 - lfo * mod_s) * sr);
            let fb = (p.chorus_feedback as f32 / 127.0) * 0.35;
            self.chorus.write(l + t1 * fb);
            self.chorus_r.write(r + t2 * fb);
            let wet = p.chorus_wet as f32 / 127.0 * 0.65;
            l += (t1 * 0.82 + t2 * 0.18) * wet;
            r += (t2 * 0.82 + t1 * 0.18) * wet;
        }
        if p.delay_level > 0 {
            let time = 0.02 + (p.delay_time as f32 / 127.0) * 0.75;
            let dl = self.delay.read(time * self.sample_rate);
            let dr = self.delay_r.read((time * 1.015) * self.sample_rate);
            let damp = p.delay_damp as f32 / 127.0;
            self.delay_lp = flush(dl + (self.delay_lp - dl) * damp * 0.9);
            self.delay_lp_r = flush(dr + (self.delay_lp_r - dr) * damp * 0.9);
            let fb = (p.delay_feedback as f32 / 127.0) * 0.85;
            let pp = p.delay_ping_pong as f32 / 127.0;
            let in_l = l * (1.0 - 0.35 * pp);
            let in_r = r * (1.0 - 0.65 * pp);
            let fb_l = self.delay_lp * (1.0 - pp) + self.delay_lp_r * pp;
            let fb_r = self.delay_lp_r * (1.0 - pp) + (self.delay_lp + l * 0.5 * pp) * pp;
            self.delay.write(in_l + fb_l * fb);
            self.delay_r.write(in_r + fb_r * fb);
            let wet = p.delay_level as f32 / 127.0;
            l += dl * wet;
            r += dr * wet;
        }
        if p.reverb_level > 0 {
            let fb = 0.6 + (p.reverb_time as f32 / 127.0) * 0.36;
            let damp = 0.05 + (p.reverb_damp as f32 / 127.0) * 0.5;
            let dens = 0.4 + (p.reverb_density as f32 / 127.0) * 0.6;
            let mono = 0.5 * (l + r);
            let c0 = self.combs[0].tick(mono, fb, damp);
            let c1 = self.combs[1].tick(mono, fb, damp);
            let c2 = self.combs[2].tick(mono, fb, damp);
            let c3 = self.combs[3].tick(mono, fb, damp);
            let mut wl = ((c0 + c2) + 0.35 * (c1 - c3)) * 0.32 * dens;
            let mut wr = ((c1 + c3) + 0.35 * (c2 - c0)) * 0.32 * dens;
            for ap in &mut self.allpasses {
                wl = ap.tick(wl);
            }
            for ap in &mut self.allpasses_r {
                wr = ap.tick(wr);
            }
            let wet = p.reverb_level as f32 / 127.0 * 0.4;
            l += wl * wet;
            r += wr * wet;
        }
        (l, r)
    }

    fn chorus_tick(&mut self, input: f32, patch: &EwiPatch) -> f32 {
        let sr = self.sample_rate;
        let lfo_hz = 0.1 + (patch.chorus_lfo_freq as f32 / 127.0) * 4.0;
        self.chorus_lfo += lfo_hz / sr;
        if self.chorus_lfo >= 1.0 {
            self.chorus_lfo -= 1.0;
        }
        let lfo = (self.chorus_lfo * std::f32::consts::TAU).sin();
        let base1 = 0.004 + (patch.chorus_delay1 as f32 / 127.0) * 0.018;
        let base2 = 0.006 + (patch.chorus_delay2 as f32 / 127.0) * 0.018;
        let mod1 = (patch.chorus_mod_lev1 as f32 / 127.0) * 0.003;
        let mod2 = (patch.chorus_mod_lev2 as f32 / 127.0) * 0.003;
        let t1 = self.chorus.read((base1 + lfo * mod1) * sr);
        let t2 = self.chorus.read((base2 - lfo * mod2) * sr);
        let fb = (patch.chorus_feedback as f32 / 127.0) * 0.35;
        self.chorus.write(input + (t1 + t2) * 0.5 * fb);
        let wet1 = patch.chorus_wet_lev1 as f32 / 127.0;
        let wet2 = patch.chorus_wet_lev2 as f32 / 127.0;
        let dry = patch.chorus_dry_level as f32 / 127.0;
        input * dry + (t1 * wet1 + t2 * wet2) * 0.5
    }

    fn delay_tick(&mut self, input: f32, patch: &EwiPatch) -> f32 {
        let time = 0.02 + (patch.delay_time as f32 / 127.0) * 0.75;
        let delayed = self.delay.read(time * self.sample_rate);
        let damp = patch.delay_damp as f32 / 127.0;
        self.delay_lp = flush(delayed + (self.delay_lp - delayed) * damp * 0.9);
        let fb = (patch.delay_feedback as f32 / 127.0) * 0.85;
        self.delay.write(input + self.delay_lp * fb);
        input * (patch.delay_dry as f32 / 127.0) + delayed * (patch.delay_level as f32 / 127.0)
    }

    fn reverb_tick(&mut self, input: f32, patch: &EwiPatch) -> f32 {
        let fb = 0.6 + (patch.reverb_time as f32 / 127.0) * 0.36;
        let damp = 0.05 + (patch.reverb_damp as f32 / 127.0) * 0.5;
        let dens = 0.4 + (patch.reverb_density as f32 / 127.0) * 0.6;
        let mut acc = 0.0;
        for comb in &mut self.combs {
            acc += comb.tick(input, fb, damp);
        }
        acc *= 0.25 * dens;
        for ap in &mut self.allpasses {
            acc = ap.tick(acc);
        }
        input * (patch.reverb_dry as f32 / 127.0) + acc * (patch.reverb_level as f32 / 127.0) * 0.4
    }
}

/// Shared stereo effects rack owned by [`crate::Rig`]: EWI-compatible chorus/delay/reverb plus
/// `[DW+]` warm drive, tilt tone EQ, ping-pong delay, and 4-line FDN stereo room.
#[derive(Debug, Clone)]
pub struct FxRack {
    fx: Fx,
    room: Room,
    tone_lp: [f32; 2],
    tone_coeff: f32,
    limiter: Limiter,
}

impl FxRack {
    const KNEE: f32 = 0.75;
    const LIMIT: f32 = 0.92;

    pub fn new(sample_rate: f32) -> Self {
        let sr = sample_rate.max(1.0);
        Self {
            fx: Fx::new(sr),
            room: Room::new(sr),
            tone_lp: [0.0; 2],
            // 1-pole crossover around 1 kHz for the tilt EQ.
            tone_coeff: 1.0 - (-std::f32::consts::TAU * 1000.0 / sr).exp(),
            limiter: Limiter::new(sr, Self::KNEE, Self::LIMIT),
        }
    }

    pub fn reset(&mut self) {
        self.fx.reset();
        self.room.reset();
        self.tone_lp = [0.0; 2];
        self.limiter.reset();
    }

    /// Process a stereo buffer in-place according to `params`.
    pub fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32], params: &FxParams) {
        if params.mode != FxMode::Custom {
            return;
        }
        let drive = params.drive as f32 / 127.0;
        let drive_g = 1.0 + drive * 3.0;
        let drive_norm = drive_g.tanh().max(0.5);
        let tone = (params.tone as f32 / 64.0).clamp(-1.0, 1.0) * 0.45;
        let room_mix = (params.room_mix as f32 / 127.0) * 0.85;

        for (l_out, r_out) in left.iter_mut().zip(right.iter_mut()) {
            let mut l = *l_out;
            let mut r = *r_out;

            if drive > 0.0 {
                l = (l * drive_g).tanh() / drive_norm;
                r = (r * drive_g).tanh() / drive_norm;
            }

            if params.tone != 0 {
                self.tone_lp[0] = flush(self.tone_lp[0] + (l - self.tone_lp[0]) * self.tone_coeff);
                self.tone_lp[1] = flush(self.tone_lp[1] + (r - self.tone_lp[1]) * self.tone_coeff);
                let hi_l = l - self.tone_lp[0];
                let hi_r = r - self.tone_lp[1];
                l = self.tone_lp[0] * (1.0 - tone * 0.6) + hi_l * (1.0 + tone);
                r = self.tone_lp[1] * (1.0 - tone * 0.6) + hi_r * (1.0 + tone);
            }

            (l, r) = self.fx.tick_stereo_params(l, r, params);

            if room_mix > 0.0 {
                let mono = 0.5 * (l + r);
                let (rl, rr) = self.room.tick(mono, room_mix);
                // Add only the wet room component so stereo chorus/delay image is preserved.
                l += rl - mono;
                r += rr - mono;
            }

            l = if l.is_finite() { l } else { 0.0 };
            r = if r.is_finite() { r } else { 0.0 };
            let gain = self.limiter.gain(l.abs().max(r.abs()));
            *l_out = l * gain;
            *r_out = r * gain;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::test_patch;

    const SR: f32 = 48_000.0;

    #[test]
    fn silence_stays_silent() {
        let patch = test_patch();
        let mut fx = Fx::new(SR);
        for _ in 0..512 {
            assert_eq!(fx.tick(0.0, &patch), 0.0);
        }
    }

    #[test]
    fn impulse_tail_decays_to_exact_zero() {
        let mut patch = test_patch();
        patch.chorus_switch = 1;
        patch.delay_level = 80;
        let mut fx = Fx::new(SR);
        fx.tick(1.0, &patch);
        let mut last = 1.0;
        for _ in 0..(SR as usize * 30) {
            last = fx.tick(0.0, &patch);
        }
        assert_eq!(last, 0.0, "tail left denormals or noise: {last}");
    }

    #[test]
    fn reset_clears_tail() {
        let patch = test_patch();
        let mut fx = Fx::new(SR);
        for _ in 0..4800 {
            fx.tick(0.5, &patch);
        }
        fx.reset();
        assert_eq!(fx.tick(0.0, &patch), 0.0);
    }

    #[test]
    fn fx_rack_presets_are_finite_and_ewi_patch_roundtrips() {
        let mut patch = test_patch();
        let extracted = FxParams::from_ewi_patch(&patch);
        assert!(!extracted.has_extensions());
        extracted.apply_to_ewi_patch(&mut patch);
        assert_eq!(patch.reverb_level, extracted.reverb_level);

        for preset in FX_PRESETS {
            let mut rack = FxRack::new(SR);
            let mut l = vec![0.0f32; 2048];
            let mut r = vec![0.0f32; 2048];
            l[0] = 0.8;
            r[0] = 0.8;
            rack.process_stereo(&mut l, &mut r, &preset.params);
            assert!(l.iter().all(|s| s.is_finite() && s.abs() <= 1.0), "preset {}", preset.name);
            assert!(r.iter().all(|s| s.is_finite() && s.abs() <= 1.0), "preset {}", preset.name);
        }
    }
}
