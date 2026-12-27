//! One analog-model voice: two oscillators, noise, four filters, formant.
//!
//! Coefficients and gains are computed once per control block (at most
//! `CONTROL_FRAMES` samples, 0.33 ms at 48 kHz); gains ramp per sample.
//!
//! Parameter meanings are partly inferred from the factory bank: fields that
//! sit at 64 in most factory patches (osc breath depth, sweep depth, beat,
//! filter LFO breath) are treated as signed and centered on 64.

use crate::ewi::patch::{EwiPatch, Filter, Osc};

use super::breath::map_breath;
use super::extended::SynthExt;
use super::filter::{cutoff_hz, flush, resonance, FilterMode, Svf, SvfCoeffs};
use super::osc::{midi_hz, mix_wave, poly_blep, Oscillator};

pub const CONTROL_FRAMES: usize = 16;

const OUTPUT_GAIN: f32 = 0.35;

/// Per-block performance input from the engine.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoiceInput {
    /// MIDI pitch including bend and glide.
    pub pitch: f32,
    /// Smoothed breath, 0..=127.
    pub breath: f32,
    /// Seconds since the last trigger; drives sweeps.
    pub age: f32,
}

#[derive(Debug, Clone, Copy, Default)]
struct Gains {
    osc1: f32,
    osc2: f32,
    noise: f32,
}

#[derive(Debug, Clone)]
pub struct Voice {
    osc1: Oscillator,
    osc2: Oscillator,
    sub_phase: f32,
    unison_osc: [Oscillator; 2],
    fm_carrier: f32,
    fm_mod: f32,
    fm_prev: f32,
    growl_phase: f32,
    pwm_phase: [f32; 2],
    lfo_phase: [f32; 4],
    /// Osc F1, Osc F2, Noise F1, Noise F2.
    filters: [Svf; 4],
    filters_r: [Svf; 2],
    formant: [Svf; 2],
    formant_r: [Svf; 2],
    vowel_l: [Svf; 3],
    vowel_r: [Svf; 3],
    drive_dc: [(f32, f32); 2],
    noise_state: u32,
    gains: Gains,
}

impl Default for Voice {
    fn default() -> Self {
        Self {
            osc1: Oscillator::default(),
            osc2: Oscillator::default(),
            sub_phase: 0.0,
            unison_osc: [Oscillator { phase: 0.23 }, Oscillator { phase: 0.67 }],
            fm_carrier: 0.0,
            fm_mod: 0.0,
            fm_prev: 0.0,
            growl_phase: 0.0,
            pwm_phase: [0.0; 2],
            lfo_phase: [0.0; 4],
            filters: Default::default(),
            filters_r: Default::default(),
            formant: Default::default(),
            formant_r: Default::default(),
            vowel_l: Default::default(),
            vowel_r: Default::default(),
            drive_dc: [(0.0, 0.0); 2],
            noise_state: 0x1234_5678,
            gains: Gains::default(),
        }
    }
}

impl Voice {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Render one control block into `out` (overwrites).
    pub fn render(&mut self, patch: &EwiPatch, sample_rate: f32, input: VoiceInput, out: &mut [f32]) {
        let n = out.len();
        if n == 0 {
            return;
        }
        let sr = sample_rate.max(1.0);
        let block_s = n as f32 / sr;
        let breath_lin = (input.breath / 127.0).clamp(0.0, 1.0);

        let (dt1, pw1, mut g1) = osc_control(&patch.osc1, &mut self.pwm_phase[0], input, sr, block_s, 0.0);
        let beat = signed(patch.osc2.beat) * 0.15;
        let (dt2, pw2, mut g2) = osc_control(&patch.osc2, &mut self.pwm_phase[1], input, sr, block_s, beat);
        if patch.osc2_xfade > 0 {
            // Guess: breath crossfades from osc 1 to osc 2.
            g1 *= 1.0 - breath_lin;
            g2 *= breath_lin;
        }
        let g_noise = noise_gain(patch.noise_level, patch.noise_breath, breath_lin);

        let amp = patch.amp_level as f32 / 127.0 * OUTPUT_GAIN;
        let target = Gains { osc1: g1 * amp, osc2: g2 * amp, noise: g_noise * amp };

        let c0 = filter_control(&patch.osc_filter1, &mut self.lfo_phase[0], input, sr, block_s);
        let c1 = match patch.osc_filter_link {
            1 => c0,
            2 => filter_control(&patch.osc_filter2, &mut self.lfo_phase[1], input, sr, block_s),
            _ => SvfCoeffs::OFF,
        };
        let c2 = filter_control(&patch.noise_filter1, &mut self.lfo_phase[2], input, sr, block_s);
        let c3 = match patch.noise_filter_link {
            1 => c2,
            2 => filter_control(&patch.noise_filter2, &mut self.lfo_phase[3], input, sr, block_s),
            _ => SvfCoeffs::OFF,
        };
        let c = [c0, c1, c2, c3];
        let formant = formant_coeffs(patch.formant_filter, sr);
        let formant_mix = match patch.formant_filter {
            1 => 0.35,
            2 => 0.28,
            _ => 0.0,
        };

        let (s1, s2, sq1) = (patch.osc1.sawtooth as f32, patch.osc1.triangle as f32, patch.osc1.square as f32);
        let (t1, t2, sq2) = (patch.osc2.sawtooth as f32, patch.osc2.triangle as f32, patch.osc2.square as f32);
        let start = self.gains;
        let inv = 1.0 / n as f32;
        let step = Gains {
            osc1: (target.osc1 - start.osc1) * inv,
            osc2: (target.osc2 - start.osc2) * inv,
            noise: (target.noise - start.noise) * inv,
        };
        let osc2_on = target.osc2 > 0.0 || start.osc2 > 0.0;
        let noise_on = target.noise > 0.0 || start.noise > 0.0;

        for (i, sample) in out.iter_mut().enumerate() {
            let k = (i + 1) as f32;
            let a1 = start.osc1 + step.osc1 * k;
            let a2 = start.osc2 + step.osc2 * k;
            let an = start.noise + step.noise * k;

            let mut osc = self.osc1.tick(dt1, pw1, s1, s2, sq1) * a1;
            if osc2_on {
                osc += self.osc2.tick(dt2, pw2, t1, t2, sq2) * a2;
            }
            osc = self.filters[0].tick(osc, &c[0]);
            osc = self.filters[1].tick(osc, &c[1]);

            let mut y = osc;
            if noise_on {
                let mut noise = self.noise() * an;
                noise = self.filters[2].tick(noise, &c[2]);
                noise = self.filters[3].tick(noise, &c[3]);
                y += noise;
            }
            if formant_mix > 0.0 {
                let p1 = self.formant[0].tick(y, &formant[0]);
                let p2 = self.formant[1].tick(y, &formant[1]);
                y = y * (1.0 - formant_mix) + (p1 + p2) * formant_mix;
            }
            *sample = if y.is_finite() { y } else { 0.0 };
        }
        self.gains = target;
    }

    /// Stereo control-block render supporting [`SynthExt`] extensions (unison stereo spread,
    /// sub-oscillator, windowed hard-sync, breath-driven FM, ring mod, warm asymmetric tube
    /// saturation, 3-formant vowel morphing, and jaw-bite throat growl).
    #[allow(clippy::too_many_arguments)]
    pub fn render_stereo(
        &mut self,
        patch: &EwiPatch,
        ext: &SynthExt,
        sample_rate: f32,
        input: VoiceInput,
        vibrato_st: f32,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        let n = left.len().min(right.len());
        if n == 0 {
            return;
        }
        if ext.is_hardware_only() {
            self.render(patch, sample_rate, input, &mut left[..n]);
            right[..n].copy_from_slice(&left[..n]);
            return;
        }
        let sr = sample_rate.max(1.0);
        let block_s = n as f32 / sr;
        let breath_lin = (input.breath / 127.0).clamp(0.0, 1.0);

        let (dt1, pw1, mut g1) = osc_control(&patch.osc1, &mut self.pwm_phase[0], input, sr, block_s, 0.0);
        let beat = signed(patch.osc2.beat) * 0.15;
        let sync_extra = if ext.hard_sync {
            let shaped = map_breath(
                input.breath,
                patch.osc2.breath_threshold,
                patch.osc2.breath_attain,
                patch.osc2.breath_curve,
            );
            ext.sync_sweep_semitones * shaped
        } else {
            0.0
        };
        let (dt2, pw2, mut g2) =
            osc_control(&patch.osc2, &mut self.pwm_phase[1], input, sr, block_s, beat + sync_extra);
        if patch.osc2_xfade > 0 {
            g1 *= 1.0 - breath_lin;
            g2 *= breath_lin;
        }
        let g_noise = noise_gain(patch.noise_level, patch.noise_breath, breath_lin);
        let vca = patch.amp_level as f32 / 127.0;
        let target = Gains { osc1: g1 * OUTPUT_GAIN, osc2: g2 * OUTPUT_GAIN, noise: g_noise * OUTPUT_GAIN };

        let c0 = filter_control(&patch.osc_filter1, &mut self.lfo_phase[0], input, sr, block_s);
        let c1 = match patch.osc_filter_link {
            1 => c0,
            2 => filter_control(&patch.osc_filter2, &mut self.lfo_phase[1], input, sr, block_s),
            _ => SvfCoeffs::OFF,
        };
        let c2 = filter_control(&patch.noise_filter1, &mut self.lfo_phase[2], input, sr, block_s);
        let c3 = match patch.noise_filter_link {
            1 => c2,
            2 => filter_control(&patch.noise_filter2, &mut self.lfo_phase[3], input, sr, block_s),
            _ => SvfCoeffs::OFF,
        };
        let c = [c0, c1, c2, c3];
        let formant = formant_coeffs(patch.formant_filter, sr);
        let formant_mix = match patch.formant_filter {
            1 => 0.35,
            2 => 0.28,
            _ => 0.0,
        };

        let vowel_coeffs = if ext.vowel_mix > 0.0 {
            let morph = (breath_lin * 0.85 + vibrato_st.max(0.0) * 0.25).clamp(0.0, 1.0);
            let f_from = ext.vowel_from.formants_hz();
            let f_to = ext.vowel_to.formants_hz();
            let qs = [4.2, 4.8, 5.5];
            std::array::from_fn(|k| {
                let hz = f_from[k] * (f_to[k] / f_from[k]).powf(morph);
                SvfCoeffs::new(hz, qs[k], sr, FilterMode::BandPass)
            })
        } else {
            [SvfCoeffs::OFF; 3]
        };

        let unison_ratio = (ext.unison_detune_cents / 1200.0).exp2();
        let dt_ul = (dt1 / unison_ratio).clamp(0.0, 0.49);
        let dt_ur = (dt1 * unison_ratio).clamp(0.0, 0.49);
        let sub_dt = (dt1 * 0.5).clamp(0.0, 0.49);
        let fm_on = ext.fm_mix > 0.0 && ext.fm_depth > 0.0;
        let f0 = dt1 * sr;
        let fm_reg_scale = (261.63 / f0.max(40.0)).sqrt().clamp(0.35, 1.35);
        let fm_idx = if fm_on {
            ext.fm_depth
                * (breath_lin.powf(ext.fm_breath_curve) + ext.fm_attack_boost * (-input.age / 0.035).exp())
                * fm_reg_scale
        } else {
            0.0
        };
        let fm_mod_dt = (dt1 * ext.fm_ratio).clamp(0.0, 0.45);
        let growl_amt = (ext.bite_growl * vibrato_st.abs() * 2.2).clamp(0.0, 0.45);
        let growl_dt = 68.0 / sr;

        let drive_g = 1.0 + ext.drive * (0.25 + 0.75 * breath_lin);
        let asym = ext.drive_asym;
        let asym_bias = asym.tanh();
        let drive_norm = drive_g.tanh().max(0.5);

        let (s1, s2, sq1) = (patch.osc1.sawtooth as f32, patch.osc1.triangle as f32, patch.osc1.square as f32);
        let (t1, t2, sq2) = (patch.osc2.sawtooth as f32, patch.osc2.triangle as f32, patch.osc2.square as f32);
        let start = self.gains;
        let inv = 1.0 / n as f32;
        let step = Gains {
            osc1: (target.osc1 - start.osc1) * inv,
            osc2: (target.osc2 - start.osc2) * inv,
            noise: (target.noise - start.noise) * inv,
        };
        let osc2_on = target.osc2 > 0.0 || start.osc2 > 0.0;
        let noise_on = target.noise > 0.0 || start.noise > 0.0;

        for i in 0..n {
            let k = (i + 1) as f32;
            let a1 = start.osc1 + step.osc1 * k;
            let a2 = start.osc2 + step.osc2 * k;
            let an = start.noise + step.noise * k;

            // Master Osc 1 (keeping phase wrap info for subsample hard-sync).
            let master_phase = self.osc1.phase;
            let o1 = mix_wave(master_phase, dt1.clamp(0.0, 0.49), pw1, s1, s2, sq1);
            let next_p1 = master_phase + dt1.clamp(0.0, 0.49);
            let wrapped = next_p1 >= 1.0;
            self.osc1.phase = if wrapped { next_p1 - 1.0 } else { next_p1 };

            let mut o2 = 0.0;
            if osc2_on {
                if ext.hard_sync {
                    let dt2c = dt2.clamp(0.0, 0.48);
                    let mut p2 = self.osc2.phase + dt2c;
                    let mut blep = 0.0;
                    if wrapped && dt1 > 1e-6 {
                        let frac = ((next_p1 - 1.0) / dt1).clamp(0.0, 1.0);
                        let new_p2 = (frac * dt2c).fract();
                        let before = mix_wave(p2.fract(), dt2c, pw2, t1, t2, sq2);
                        let after = mix_wave(new_p2, dt2c, pw2, t1, t2, sq2);
                        blep = (after - before) * poly_blep(frac, 1.0) * 0.5;
                        p2 = new_p2;
                    } else if p2 >= 1.0 {
                        p2 = p2.fract();
                    }
                    self.osc2.phase = p2;
                    // Smooth master-cycle window tames harsh Nyquist sync buzz into a vocal cry.
                    let win = (0.5 - 0.5 * (std::f32::consts::TAU * self.osc1.phase).cos()).powf(0.32);
                    o2 = (mix_wave(self.osc2.phase, dt2c, pw2, t1, t2, sq2) + blep) * win;
                } else {
                    o2 = self.osc2.tick(dt2, pw2, t1, t2, sq2);
                }
            }

            let mut base_l = o1 * a1 + o2 * a2;
            let mut base_r = base_l;

            if ext.ring_mod > 0.0 && osc2_on {
                let rm = o1 * o2 * a1 * ext.ring_mod * breath_lin;
                base_l += rm;
                base_r += rm;
            }

            if ext.unison_mix > 0.0 {
                let ul = self.unison_osc[0].tick(dt_ul, pw1, s1, s2, sq1) * a1;
                let ur = self.unison_osc[1].tick(dt_ur, pw1, s1, s2, sq1) * a1;
                let m = ext.unison_mix.clamp(0.0, 1.0);
                let norm = 1.0 / (1.0 + 0.55 * m);
                base_l = (base_l + ul * m) * norm;
                base_r = (base_r + ur * m) * norm;
            }

            if fm_on {
                let m_sig = (std::f32::consts::TAU * self.fm_mod + ext.fm_feedback * self.fm_prev).sin();
                self.fm_prev = m_sig;
                let c_sig = (std::f32::consts::TAU * self.fm_carrier + fm_idx * m_sig).sin() * a1 * 1.15;
                self.fm_mod = (self.fm_mod + fm_mod_dt).fract();
                self.fm_carrier = (self.fm_carrier + dt1.clamp(0.0, 0.49)).fract();
                let fm_m = ext.fm_mix.clamp(0.0, 1.0);
                base_l = base_l * (1.0 - fm_m) + c_sig * fm_m;
                base_r = base_r * (1.0 - fm_m) + c_sig * fm_m;
            }

            if ext.sub_level > 0.0 {
                let sub = (std::f32::consts::TAU * self.sub_phase).sin() * a1 * ext.sub_level;
                self.sub_phase = (self.sub_phase + sub_dt).fract();
                base_l += sub;
                base_r += sub;
            }

            if growl_amt > 0.0 {
                let g = 1.0 - growl_amt * (0.5 + 0.5 * (std::f32::consts::TAU * self.growl_phase).sin());
                self.growl_phase = (self.growl_phase + growl_dt).fract();
                base_l *= g;
                base_r *= g;
            }

            let mut yl = self.filters[0].tick(base_l, &c[0]);
            let mut yr = self.filters_r[0].tick(base_r, &c[0]);

            if ext.drive > 0.0 {
                let shape = |x: f32, dc: &mut (f32, f32)| {
                    let s = ((x * drive_g * 2.2 + asym).tanh() - asym_bias) / (drive_norm * 2.0);
                    let hp = s - dc.0 + 0.996 * dc.1;
                    *dc = (s, flush(hp));
                    hp
                };
                yl = shape(yl, &mut self.drive_dc[0]);
                yr = shape(yr, &mut self.drive_dc[1]);
            }

            yl = self.filters[1].tick(yl, &c[1]);
            yr = self.filters_r[1].tick(yr, &c[1]);

            if noise_on {
                let mut noise = self.noise() * an;
                noise = self.filters[2].tick(noise, &c[2]);
                noise = self.filters[3].tick(noise, &c[3]);
                yl += noise;
                yr += noise;
            }

            if formant_mix > 0.0 {
                let pl = self.formant[0].tick(yl, &formant[0]) + self.formant[1].tick(yl, &formant[1]);
                let pr = self.formant_r[0].tick(yr, &formant[0]) + self.formant_r[1].tick(yr, &formant[1]);
                yl = yl * (1.0 - formant_mix) + pl * formant_mix;
                yr = yr * (1.0 - formant_mix) + pr * formant_mix;
            }

            if ext.vowel_mix > 0.0 {
                let weights = [1.0, 0.68, 0.38];
                let vl: f32 = (0..3).map(|b| self.vowel_l[b].tick(yl, &vowel_coeffs[b]) * weights[b]).sum();
                let vr: f32 = (0..3).map(|b| self.vowel_r[b].tick(yr, &vowel_coeffs[b]) * weights[b]).sum();
                let vm = ext.vowel_mix.clamp(0.0, 1.0);
                yl = yl * (1.0 - vm) + vl * 1.45 * vm;
                yr = yr * (1.0 - vm) + vr * 1.45 * vm;
            }

            yl *= vca;
            yr *= vca;
            left[i] = if yl.is_finite() { yl } else { 0.0 };
            right[i] = if yr.is_finite() { yr } else { 0.0 };
        }
        self.gains = target;
    }

    #[inline]
    fn noise(&mut self) -> f32 {
        self.noise_state ^= self.noise_state << 13;
        self.noise_state ^= self.noise_state >> 17;
        self.noise_state ^= self.noise_state << 5;
        (self.noise_state as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

/// Returns (phase increment, pulse width, gain) for one oscillator.
fn osc_control(p: &Osc, pwm_phase: &mut f32, input: VoiceInput, sr: f32, block_s: f32, detune: f32) -> (f32, f32, f32) {
    let octave = p.octave as f32 - 64.0;
    let semitone = p.semitone as f32 - 64.0;
    let fine_cents = p.fine as f32 - 64.0;
    let sweep = signed(p.sweep_depth) * 12.0 * sweep_env(p.sweep_time, input.age);
    let pitch = input.pitch + octave * 12.0 + semitone + fine_cents / 100.0 + detune + sweep;
    let dt = midi_hz(pitch) / sr;

    let pwm_hz = p.pwm_freq as f32 / 127.0 * 12.0;
    *pwm_phase = (*pwm_phase + pwm_hz * block_s).fract();
    let pwm = (*pwm_phase * std::f32::consts::TAU).sin() * (p.pwm_depth as f32 / 127.0) * 0.45;
    // Factory woodwind/clarinet patches store `pulse_width = 0` for a centered 50% square wave
    // (only odd harmonics); non-zero values map linearly across duty cycle (13≈10%, 63≈50%, 95≈75%, 114≈90%).
    let base_pw = if p.pulse_width == 0 { 0.5 } else { p.pulse_width as f32 / 127.0 };
    let pw = (base_pw + pwm).clamp(0.05, 0.95);

    let shaped = map_breath(input.breath, p.breath_threshold, p.breath_attain, p.breath_curve);
    let depth = signed(p.breath_depth);
    let env = (shaped * (1.0 + depth * (shaped - 1.0))).clamp(0.0, 1.0);
    let level = p.level as f32 / 127.0;
    (dt, pw, env * level)
}

fn filter_control(p: &Filter, lfo_phase: &mut f32, input: VoiceInput, sr: f32, block_s: f32) -> SvfCoeffs {
    let mode = FilterMode::from_stored(p.mode);
    if matches!(mode, FilterMode::Off) {
        return SvfCoeffs::OFF;
    }
    let shaped = map_breath(input.breath, 0, 0, p.breath_curve);
    // Stored `freq` is the open (full-breath) cutoff; `breath_mod` closes the filter below it
    // at low breath so soft playing stays warm and opens smoothly with air.
    let breath_oct = -(1.0 - shaped) * (p.breath_mod as f32 / 127.0) * 6.0;
    let sweep_oct = signed(p.sweep_depth) * 4.0 * sweep_env(p.sweep_time, input.age);

    let mut lfo_oct = 0.0;
    if p.lfo_depth > 0 {
        let rate = 0.05 + (p.lfo_freq as f32 / 127.0).powi(2) * 20.0;
        *lfo_phase = (*lfo_phase + rate * block_s).fract();
        let above = map_breath(input.breath, p.lfo_threshold, 0, 64);
        let depth = p.lfo_depth as f32 / 127.0 * 2.0 * (1.0 + signed(p.lfo_breath) * above).max(0.0);
        lfo_oct = (*lfo_phase * std::f32::consts::TAU).sin() * depth;
    }

    let hz = cutoff_hz(p.freq, p.key_follow, input.pitch, breath_oct + sweep_oct + lfo_oct);
    SvfCoeffs::new(hz, resonance(p.q), sr, mode)
}

/// Guessed vowel peaks for Woodwind / Strings.
fn formant_coeffs(kind: u8, sr: f32) -> [SvfCoeffs; 2] {
    let (f1, f2) = match kind {
        1 => (720.0, 1220.0),
        2 => (420.0, 2100.0),
        _ => return [SvfCoeffs::OFF; 2],
    };
    [SvfCoeffs::new(f1, 3.2, sr, FilterMode::BandPass), SvfCoeffs::new(f2, 2.6, sr, FilterMode::BandPass)]
}

/// Factory patches use noise levels of 4–26 for breathy sounds, so the level scale
/// must be steep at the bottom. Noise breath 127 follows breath linearly; 0 is flatter.
fn noise_gain(level: u8, breath_amount: u8, breath_lin: f32) -> f32 {
    if level == 0 {
        return 0.0;
    }
    let level = (level as f32 / 127.0).powf(0.6);
    let follow = breath_amount as f32 / 127.0;
    level * (breath_lin.sqrt() + (breath_lin - breath_lin.sqrt()) * follow)
}

/// Decays from 1 to 0 after a trigger; stored time 0 is instant.
fn sweep_env(time: u8, age: f32) -> f32 {
    if time == 0 {
        return 0.0;
    }
    let tau = 0.002 + (time as f32 / 127.0).powi(2) * 2.0;
    (-age / tau).exp()
}

fn signed(value: u8) -> f32 {
    (value as f32 - 64.0) / 64.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::test_patch;
    use crate::EwiPatch;

    const SR: f32 = 48_000.0;

    fn peak(voice: &mut Voice, patch: &EwiPatch, breath: f32, blocks: usize) -> f32 {
        let mut out = [0.0; CONTROL_FRAMES];
        let mut peak = 0.0f32;
        for b in 0..blocks {
            let input = VoiceInput { pitch: 60.0, breath, age: b as f32 * CONTROL_FRAMES as f32 / SR };
            voice.render(patch, SR, input, &mut out);
            peak = out.iter().fold(peak, |p, s| p.max(s.abs()));
        }
        peak
    }

    #[test]
    fn silent_at_zero_breath() {
        let patch = test_patch();
        assert!(peak(&mut Voice::default(), &patch, 0.0, 64) < 1e-6);
    }

    #[test]
    fn singing_saw_makes_sound_with_breath() {
        let patch = test_patch();
        let p = peak(&mut Voice::default(), &patch, 100.0, 256);
        assert!(p > 0.02, "factory saw was too quiet: {p}");
        assert!(p < 1.5, "factory saw too hot: {p}");
    }

    #[test]
    fn more_breath_is_louder() {
        let patch = test_patch();
        let soft = peak(&mut Voice::default(), &patch, 30.0, 256);
        let loud = peak(&mut Voice::default(), &patch, 120.0, 256);
        assert!(loud > soft * 1.5, "soft {soft} loud {loud}");
    }

    #[test]
    fn every_factory_patch_is_finite_and_bounded() {
        let Some(bytes) = crate::test_support::factory("EWI4000_FactoryBank.syx") else {
            return;
        };
        for chunk in bytes.chunks(crate::PATCH_LENGTH) {
            let patch = EwiPatch::from_bytes(chunk).unwrap();
            let p = peak(&mut Voice::default(), &patch, 127.0, 600);
            assert!(p.is_finite() && p < 4.0, "{} peaked at {p}", patch.name_string());
        }
    }

    #[test]
    fn wood_wind_noise_is_audible() {
        let Some(bytes) = crate::test_support::factory("EWI4000_FactoryBank.syx") else {
            return;
        };
        let mut patch = bytes
            .chunks(crate::PATCH_LENGTH)
            .map(|c| EwiPatch::from_bytes(c).unwrap())
            .find(|p| p.name_string() == "Wood Wind")
            .unwrap();
        let with_osc = peak(&mut Voice::default(), &patch, 80.0, 400);
        patch.osc1.level = 0;
        patch.osc2.level = 0;
        let noise_only = peak(&mut Voice::default(), &patch, 80.0, 400);
        let db = 20.0 * (noise_only / with_osc).log10();
        assert!(db > -24.0 && db < -6.0, "Wood Wind noise sits {db:.1} dB below the full voice");
    }

    #[test]
    fn wood_wind_noise_rises_with_pitch() {
        let Some(bytes) = crate::test_support::factory("EWI4000_FactoryBank.syx") else {
            return;
        };
        let mut patch = bytes
            .chunks(crate::PATCH_LENGTH)
            .map(|c| EwiPatch::from_bytes(c).unwrap())
            .find(|p| p.name_string() == "Wood Wind")
            .unwrap();
        patch.osc1.level = 0;
        patch.osc2.level = 0;
        let rms = |pitch: f32| {
            let mut voice = Voice::default();
            let mut out = [0.0; CONTROL_FRAMES];
            let mut sum = 0.0;
            let blocks = 3000;
            for _ in 0..blocks {
                voice.render(&patch, SR, VoiceInput { pitch, breath: 70.0, age: 1.0 }, &mut out);
                sum += out.iter().map(|s| s * s).sum::<f32>();
            }
            (sum / (blocks * CONTROL_FRAMES) as f32).sqrt()
        };
        let low = rms(48.0);
        let high = rms(84.0);
        let db = 20.0 * (high / low).log10();
        println!("Wood Wind noise C3 -> C6: {db:+.1} dB");
        assert!(db > 3.0, "noise should be louder on high notes, got {db:+.1} dB");
    }

    #[test]
    fn noise_off_at_level_zero_and_zero_breath() {
        assert_eq!(noise_gain(0, 127, 1.0), 0.0);
        assert_eq!(noise_gain(82, 8, 0.0), 0.0);
        assert!(noise_gain(4, 127, 0.7) > 0.08);
    }

    #[test]
    fn sweep_env_decays() {
        assert_eq!(sweep_env(0, 0.0), 0.0);
        assert!(sweep_env(64, 0.0) > 0.99);
        assert!(sweep_env(64, 2.0) < 0.05);
    }

    #[test]
    fn pulse_width_zero_is_centered_square_with_suppressed_even_harmonics() {
        let mut patch = test_patch();
        patch.osc1.sawtooth = 0;
        patch.osc1.triangle = 0;
        patch.osc1.square = 127;
        patch.osc1.pulse_width = 0;
        patch.osc1.pwm_depth = 0;
        patch.osc2.level = 0;
        patch.osc_filter1.mode = 4; // Off
        patch.osc_filter_link = 0;
        let mut voice = Voice::default();
        let n = 4800;
        let mut buf = vec![0.0; n];
        for chunk in buf.chunks_mut(CONTROL_FRAMES) {
            voice.render(&patch, SR, VoiceInput { pitch: 69.0, breath: 127.0, age: 1.0 }, chunk);
        }
        // Measure fundamental (440 Hz) vs 2nd harmonic (880 Hz) via DFT on the steady second half.
        let slice = &buf[n / 2..];
        let mag = |hz: f32| {
            let (mut re, mut im) = (0.0f32, 0.0f32);
            for (i, &s) in slice.iter().enumerate() {
                let ph = std::f32::consts::TAU * hz * i as f32 / SR;
                re += s * ph.cos();
                im += s * ph.sin();
            }
            (re * re + im * im).sqrt()
        };
        assert!(mag(880.0) < mag(440.0) * 0.05, "pw=0 should be 50% square (f1={}, f2={})", mag(440.0), mag(880.0));
    }

    #[test]
    fn osc_filter_link_one_cascades_filter1_in_series() {
        let Some(saw) = crate::test_support::singing_saw() else {
            return;
        };
        let mut patch = saw;
        patch.osc1.sawtooth = 127;
        patch.osc2.level = 0;
        patch.osc_filter1.mode = 0;
        patch.osc_filter1.freq = 64;
        patch.osc_filter1.q = 5;
        patch.osc_filter1.breath_mod = 0;
        patch.osc_filter2.mode = 4; // Off — link=1 must still cascade filter 1.
        let mut render_rms = |link: u8| {
            patch.osc_filter_link = link;
            let mut voice = Voice::default();
            let mut buf = vec![0.0; 4800];
            for chunk in buf.chunks_mut(CONTROL_FRAMES) {
                voice.render(&patch, SR, VoiceInput { pitch: 81.0, breath: 127.0, age: 1.0 }, chunk);
            }
            let s = &buf[2400..];
            (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt()
        };
        let two_pole = render_rms(0);
        let four_pole = render_rms(1);
        assert!(
            four_pole < two_pole * 0.5,
            "link=1 should attenuate above cutoff more strongly: 2p={two_pole}, 4p={four_pole}"
        );
    }
}
