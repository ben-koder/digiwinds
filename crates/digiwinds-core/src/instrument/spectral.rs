//! Spectral wind instrument: harmonics + breath noise, driven by acoustic rules from a `Profile`.
//!
//! Per control block (16 samples): articulation, pitch, oscillation build-up, and a
//! target amplitude for every partial:
//!
//!   A_n = loudness(drive) · n^-slope · E(n·f0) · brightness^(κ(n-1)) · n^brass(drive)
//!
//! E is the fixed spectral envelope (formants, tone-hole/bell cutoff), the power law is
//! Worman's rule, and brass is the nonlinear steepening at ff. Per sample: one sin/cos and a
//! Chebyshev recurrence for all harmonics, plus band-pass turbulence and bore-resonated noise.
//!
//! Real-time safe: allocation only in `new`, bounded work per sample.

use super::articulation::{smoothstep, Articulation, Phase};
use super::profile::Profile;
use super::room::Room;
use super::waveguide::parts::noise_gain;
use crate::perform::Control;
use crate::synth::{flush, midi_hz, BreathSmoother, FilterMode, Performance, Svf, SvfCoeffs};

pub const MAX_PARTIALS: usize = 48;
const BLOCK: usize = 16;
/// RMS of the harmonic part at full drive, before the profile gain.
const TARGET_RMS: f32 = 0.16;
const MAX_PARTIAL_HZ: f32 = 16_000.0;
const COMB_MIN_HZ: f32 = 20.0;
const COMB_FEEDBACK: f32 = 0.85;
/// The spectral envelope is re-evaluated when pitch moves more than this.
const SHAPE_REFRESH_SEMITONES: f32 = 0.03;
const SILENT: f32 = 1e-4;
const CHIFF_S: f32 = 0.015;
/// Level the new oscillation regime starts from after a leap (the old one is still sounding).
const REGIME_SEED: f32 = 0.3;
/// Intervals up to this glide; larger ones switch oscillation regime.
/// Largest drive dip; the flute needs nearly full closure to dip as deep as recorded.
const MAX_DIP: f32 = 0.97;
const STEP_SEMITONES: f32 = 2.5;
/// The new regime of a leap builds in this fraction of slur_ms (measured leaps switch in ~0-3 ms).
const REGIME_FRACTION: f32 = 0.5;
/// Bend motion faster than this is vibrato (3–9 Hz); slower is a deliberate bend.
const VIBRATO_SPLIT_HZ: f32 = 1.5;
const VIBRATO_MAX_DB: f32 = 9.0;
const NOISE_GAIN: f32 = 0.5;
/// Safety limiter: instant attack, slow release; transparent below the threshold.
const LIMIT: f32 = 0.9;
const LIMIT_RELEASE_S: f32 = 0.08;
/// Rate (Hz) and weight of the drift components; summed they give a roughly 1/f spectrum.
const DRIFT: [(f32, f32); 3] = [(0.4, 0.6), (2.5, 0.3), (11.0, 0.1)];

#[derive(Debug, Clone)]
pub struct SpectralInstrument {
    sr: f32,
    /// Owned copy (plain data), so fitting can render variants and hosts can swap it without allocating.
    profile: Profile,
    pub perf: Performance,
    breath: BreathSmoother,

    phase: f32,
    dt: f32,
    follower: Follower,
    /// Fingered pitch after slur and glide transitions; bend and modulation go on top.
    note_pitch: f32,
    /// Oscillation amplitude 0..1: grows logistically after an attack, decays on release.
    env: f32,
    noise_env: f32,

    amp: [f32; MAX_PARTIALS],
    step: [f32; MAX_PARTIALS],
    target: [f32; MAX_PARTIALS],
    /// Partials the sample loop runs, including ones still ramping to zero.
    active: usize,
    shape: [f32; MAX_PARTIALS],
    ln_n: [f32; MAX_PARTIALS],
    /// Schroeder phases (cos, sin): same spectrum as zero phase, crest factor ~3 instead of ~15.
    phase_c: [f32; MAX_PARTIALS],
    phase_s: [f32; MAX_PARTIALS],
    partials: usize,
    shape_pitch: f32,
    shape_formant_oct: f32,
    norm: f32,
    /// RMS gain of full brassiness over the plain shape at this pitch.
    brass_gain: f32,
    sub_phase: f32,
    sub_amp: f32,
    shimmer_phase: f32,

    rng: u32,
    /// Turbulence and bore-resonated noise amplitudes.
    noise_amp: [f32; 2],
    noise_bp: Svf,
    comb: Vec<f32>,
    comb_idx: usize,
    comb_lp: f32,
    dc: (f32, f32),

    pitch_drift: [f32; 3],
    level_drift: [f32; 3],
    room: Room,
    limit_env: f32,
    limit_release: f32,

    /// After a slur, the old oscillation regime keeps sounding at its own pitch while it decays.
    fade_amp: [f32; MAX_PARTIALS],
    fade_phase: f32,
    fade_dt: f32,
    fade_active: usize,
    fade_gain: f32,
    /// Growth of the new regime after a slur, 0..1 (1 when not slurring).
    regime: f32,
    /// Slow part of the bend (plates, deliberate bends); the rest is vibrato.
    bend_slow: f32,
}

/// Per-block values the sample loop needs.
struct Block {
    /// Partials with a non-zero target this block.
    sounding: usize,
    dt: f32,
    sub_amp: f32,
    /// Old-regime gain at the start and end of the block.
    fade: [f32; 2],
    noise: [f32; 2],
    noise_bp: SvfCoeffs,
    comb_delay: f32,
    comb_lp: f32,
}

/// Holds the partials in step with another oscillator: a phase-locked loop on its fundamental.
/// Two sounds a few cents apart beat; in step they are one tone.
#[derive(Debug, Clone, Copy, Default)]
struct Follower {
    /// The other's fundamental as seen from this oscillator's phase, averaged twice.
    seen: [(f32, f32); 2],
    /// Its mean square.
    power: f32,
    /// Correction as a share of the frequency.
    pull: f32,
}

impl Follower {
    /// Periods averaged by each stage.
    const PERIODS: f32 = 1.5;
    /// The largest correction, as a share of the frequency: about 34 cents.
    const REACH: f32 = 0.02;
    /// How much larger it may be when a note begins, and for how many periods. Less than half a
    /// period has to be made up, too short for a change of pitch to be heard.
    const HURRY: (f32, f32) = (10.0, 8.0);
    /// Half turns of phase to the largest correction, inverted.
    const SLOPE: f32 = 6.0;
    /// Amplitude of a fundamental, against the whole sound, that is too weak to follow.
    const FAINT: f32 = 0.03;

    fn ratio(&self) -> f32 {
        1.0 + self.pull
    }

    /// `periods`: since the note began.
    fn hear(&mut self, lead: impl Iterator<Item = f32>, phase: f32, dt: f32, strength: f32, periods: f32) {
        if strength <= 0.0 || dt <= 0.0 {
            *self = Self::default();
            return;
        }
        let (mut re, mut im, mut square, mut n) = (0.0, 0.0, 0.0, 0.0);
        for x in lead {
            let (s, c) = (std::f32::consts::TAU * (phase + dt * n)).sin_cos();
            re += x * s;
            im += x * c;
            square += x * x;
            n += 1.0;
        }
        let a = 1.0 - (-n * dt / Self::PERIODS).exp();
        let mut now = (re / n, im / n);
        for stage in &mut self.seen {
            stage.0 = flush(stage.0 + (now.0 - stage.0) * a);
            stage.1 = flush(stage.1 + (now.1 - stage.1) * a);
            now = *stage;
        }
        self.power = flush(self.power + (square / n - self.power) * a);
        // `now` is half the fundamental's amplitude; `im` is how far it is ahead.
        let size = now.0.hypot(now.1);
        let sure = 4.0 * size * size / (4.0 * size * size + Self::FAINT * Self::FAINT * self.power + 1e-12);
        let ahead = if size > 0.0 { now.1.atan2(now.0) / std::f32::consts::PI } else { 0.0 };
        let reach = Self::REACH * (1.0 + Self::HURRY.0 * (-periods / Self::HURRY.1).exp());
        self.pull = strength * sure * reach * (Self::SLOPE * ahead).clamp(-1.0, 1.0);
        // What the correction will do is known: taken out of the averages at once, their delay does
        // not make the loop swing.
        let (s, c) = (std::f32::consts::TAU * self.pull * dt * n).sin_cos();
        for (re, im) in &mut self.seen {
            (*re, *im) = (*re * c + *im * s, *im * c - *re * s);
        }
    }
}

impl SpectralInstrument {
    pub fn new(sample_rate: f32, profile: &Profile) -> Self {
        let sr = sample_rate.max(1.0);
        let mut ln_n = [0.0; MAX_PARTIALS];
        let mut phase_c = [0.0; MAX_PARTIALS];
        let mut phase_s = [0.0; MAX_PARTIALS];
        for k in 0..MAX_PARTIALS {
            let n = (k + 1) as f32;
            ln_n[k] = n.ln();
            let phi = -std::f32::consts::PI * n * (n - 1.0) / MAX_PARTIALS as f32;
            (phase_s[k], phase_c[k]) = phi.sin_cos();
        }
        Self {
            sr,
            profile: *profile,
            perf: Performance::default(),
            breath: BreathSmoother::default(),
            phase: 0.0,
            dt: 0.0,
            follower: Follower::default(),
            note_pitch: 60.0,
            env: 0.0,
            noise_env: 0.0,
            amp: [0.0; MAX_PARTIALS],
            step: [0.0; MAX_PARTIALS],
            target: [0.0; MAX_PARTIALS],
            active: 0,
            shape: [0.0; MAX_PARTIALS],
            ln_n,
            phase_c,
            phase_s,
            partials: 0,
            shape_pitch: f32::NAN,
            shape_formant_oct: 0.0,
            norm: 0.0,
            brass_gain: 1.0,
            sub_phase: 0.0,
            sub_amp: 0.0,
            shimmer_phase: 0.0,
            rng: 0x2545_f491,
            noise_amp: [0.0; 2],
            noise_bp: Svf::default(),
            comb: vec![0.0; (sr / COMB_MIN_HZ) as usize + 4],
            comb_idx: 0,
            comb_lp: 0.0,
            dc: (0.0, 0.0),
            pitch_drift: [0.0; 3],
            level_drift: [0.0; 3],
            room: Room::new(sr),
            limit_env: LIMIT,
            limit_release: (-1.0 / (LIMIT_RELEASE_S * sr)).exp(),
            fade_amp: [0.0; MAX_PARTIALS],
            fade_phase: 0.0,
            fade_dt: 0.0,
            fade_active: 0,
            fade_gain: 0.0,
            regime: 1.0,
            bend_slow: 0.0,
        }
    }

    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    pub fn set_profile(&mut self, profile: &Profile) {
        self.profile = *profile;
        self.shape_pitch = f32::NAN;
    }

    pub fn articulation(&self) -> Articulation {
        self.perf.part.articulation().for_break(self.profile.register_break)
    }

    /// Silence everything, including the room; keep breath calibration and profile. No allocation.
    pub fn reset(&mut self) {
        self.perf.reset();
        self.clear();
    }

    /// Silences the sound itself, leaving the part it plays alone.
    pub fn clear(&mut self) {
        self.breath.reset();
        self.phase = 0.0;
        self.follower = Follower::default();
        self.dt = 0.0;
        self.note_pitch = 60.0;
        self.env = 0.0;
        self.noise_env = 0.0;
        self.amp = [0.0; MAX_PARTIALS];
        self.step = [0.0; MAX_PARTIALS];
        self.target = [0.0; MAX_PARTIALS];
        self.active = 0;
        self.shape_pitch = f32::NAN;
        self.shape_formant_oct = 0.0;
        self.sub_phase = 0.0;
        self.sub_amp = 0.0;
        self.shimmer_phase = 0.0;
        self.noise_amp = [0.0; 2];
        self.noise_bp.reset();
        self.comb.fill(0.0);
        self.comb_idx = 0;
        self.comb_lp = 0.0;
        self.dc = (0.0, 0.0);
        self.pitch_drift = [0.0; 3];
        self.level_drift = [0.0; 3];
        self.room.reset();
        self.limit_env = LIMIT;
        self.fade_amp = [0.0; MAX_PARTIALS];
        self.fade_active = 0;
        self.fade_gain = 0.0;
        self.regime = 1.0;
        self.bend_slow = 0.0;
    }

    /// Mono: the average of the stereo room.
    pub fn render(&mut self, out: &mut [f32]) {
        for chunk in out.chunks_mut(BLOCK) {
            let mut right = [0.0f32; BLOCK];
            let right = &mut right[..chunk.len()];
            let ctl = self.perf.part.tick(chunk.len() as f32 / self.sr);
            self.render_block(&ctl, chunk, right);
            for (l, r) in chunk.iter_mut().zip(right.iter()) {
                *l = 0.5 * (*l + *r);
            }
        }
    }

    /// Instrument centred, room in stereo. `left` and `right` must have the same length.
    pub fn render_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.chunks_mut(BLOCK).zip(right.chunks_mut(BLOCK)) {
            let ctl = self.perf.part.tick(l.len() as f32 / self.sr);
            self.render_block(&ctl, l, r);
        }
    }

    /// Keeps the coming block's fundamental in step with `lead`, another sound of the same note over
    /// the same frames, `since` seconds after the note began. `strength` 0 = plays its own pitch.
    pub(super) fn follow(&mut self, lead: impl Iterator<Item = f32>, strength: f32, since: f32) {
        self.follower.hear(lead, self.phase, self.dt, strength, since * self.sr * self.dt);
    }

    /// One control block (at most 16 frames) of a part whose tick the caller has already run.
    pub fn render_block(&mut self, ctl: &Control, left: &mut [f32], right: &mut [f32]) {
        let block = self.control(ctl, left.len());
        self.synth(&block, left, right);
    }

    fn control(&mut self, ctl: &Control, n: usize) -> Block {
        let p = self.profile;
        let sr = self.sr;
        let block_s = n as f32 / sr;
        let triggers = ctl.triggers;
        let gate = ctl.gate;
        let raw = ctl.breath;
        let art = ctl.art.for_break(p.register_break);
        let breath = self.breath.advance(raw, n, sr) / 127.0;
        let drive_in = breath.powf(p.breath_curve);

        // Pitch. Measured (Philharmonia legato and trills): steps glide continuously in ~10-15 ms
        // (one tone hole changes the bore gradually); leaps switch at once between oscillation
        // regimes, the old one decaying while the new one builds. The glide plate is a portamento.
        let target = ctl.pitch;
        let plate_tau = ctl.glide_s;
        let gliding = plate_tau > 0.0;
        let leap = (target - self.note_pitch).abs() > STEP_SEMITONES;
        if triggers.rising {
            self.note_pitch = target;
            self.regime = 1.0;
            self.fade_gain = 0.0;
        } else if gliding || !leap || p.leap_glide_ms > 0.0 {
            // 10 → 90 % in slur_ms (or leap_glide_ms on fretless/vocal leaps): tau = ms / ln 9.
            let tau = if gliding {
                plate_tau
            } else if leap && p.leap_glide_ms > 0.0 {
                (p.leap_glide_ms / 1000.0 / 9f32.ln()).max(1e-4)
            } else {
                (p.slur_ms / 1000.0 / 9f32.ln()).max(1e-4)
            };
            self.note_pitch += (target - self.note_pitch) * (1.0 - (-block_s / tau).exp());
        } else {
            // In fast runs a slur can arrive mid-crossfade: keep the louder bank as the fading one.
            let power = |a: &[f32]| a.iter().map(|x| x * x).sum::<f32>();
            if power(&self.amp[..self.active])
                >= self.fade_gain * self.fade_gain * power(&self.fade_amp[..self.fade_active])
            {
                self.fade_amp = self.amp;
                self.fade_phase = self.phase;
                self.fade_dt = self.dt;
                self.fade_active = self.active;
                self.fade_gain = 1.0;
            }
            self.amp = [0.0; MAX_PARTIALS];
            // The crossfade alone dips about 3.7 dB at a 0.3 seed; octaves start higher.
            self.regime = if (target - self.note_pitch).abs() >= 11.5 { p.octave_seed } else { REGIME_SEED };
            self.note_pitch = target;
        }
        let regime_s = (p.slur_ms / 1000.0 * REGIME_FRACTION).max(1e-3);
        if self.regime < 1.0 {
            self.regime = (self.regime + self.regime * (1.0 - self.regime) * (block_s / regime_s).min(0.5)).min(1.0);
            if self.regime > 0.999 {
                self.regime = 1.0;
            }
        }
        let fade_from = self.fade_gain;
        self.fade_gain *= (-block_s / regime_s).exp();
        if self.fade_gain < SILENT {
            self.fade_gain = 0.0;
        }
        let bend = ctl.bend_semitones(p.bend_range);
        self.bend_slow += (bend - self.bend_slow) * (1.0 - (-std::f32::consts::TAU * VIBRATO_SPLIT_HZ * block_s).exp());
        let vibrato = bend - self.bend_slow;
        let vibrato_gain =
            db_gain((p.vibrato_level_db * vibrato).clamp(-VIBRATO_MAX_DB, VIBRATO_MAX_DB) / p.loudness_exp.max(0.1));
        let scoop = -p.scoop_cents / 100.0
            * (0.4 + 0.6 * art.strength)
            * (-art.since_attack / (p.scoop_ms / 1000.0).max(1e-3)).exp();
        let breath_pitch = p.breath_pitch_cents / 100.0 * (drive_in - 0.6) / 0.4;
        let (pitch_drift, level_drift) = self.drift(block_s);
        let pitch = self.note_pitch + bend + scoop + breath_pitch + pitch_drift * p.jitter_cents / 100.0;
        let f0 = midi_hz(pitch);
        let rel = f0 / midi_hz(p.ref_note);

        // Oscillation builds up like a self-sustained oscillator: exponential growth, then
        // saturation. A hard tongue starts it from a larger kick and grows it faster.
        if gate {
            if triggers.rising {
                // Small kick: attack speed comes from tau, so slow (flute) attacks stay slow.
                self.env = self.env.max(0.02 + 0.06 * art.strength);
            }
            self.env = self.env.max(0.01);
            // Pitch scaling limited to ±2 octaves: the EWI plays far outside every instrument's range.
            let tau = (p.attack_ms / 1000.0 * rel.clamp(0.25, 4.0).powf(-p.attack_pitch_exp) * 1.25
                / (1.0 + p.tongue_speed * art.strength)
                * drive_in.max(0.05).powf(-p.attack_drive_exp))
            .clamp(0.001, 0.4);
            self.env = (self.env + self.env * (1.0 - self.env) * (block_s / tau).min(0.5)).min(1.0);
            self.noise_env = 1.0;
        } else {
            let tau = p.release_ms / 1000.0 * rel.powf(-0.3);
            self.env *= (-block_s / tau).exp();
            self.noise_env *= (-block_s / (tau * 1.5)).exp();
            if self.env < SILENT {
                self.env = 0.0;
            }
            if self.noise_env < SILENT {
                self.noise_env = 0.0;
            }
        }

        let (dip, slur_noise) = slur_shape(&p, &art);
        // Accent: a tongued attack overshoots the sustain; applied to drive, so it is brighter too.
        let accent = if p.accent_db != 0.0 {
            let peak = db_gain(p.accent_db / p.loudness_exp.max(0.1)) - 1.0;
            1.0 + peak
                * (p.accent_soft + (1.0 - p.accent_soft) * art.strength)
                * (-art.since_attack / (p.accent_ms / 1000.0).max(1e-3)).exp()
        } else {
            1.0
        };
        let drive = drive_in * self.env * (1.0 - dip) * accent * self.regime * vibrato_gain;

        let formant_oct = if p.formant_breath_oct != 0.0 {
            p.formant_breath_oct * ((drive - 0.35) + 0.25 * bend.max(0.0))
        } else {
            0.0
        };
        if (pitch - self.shape_pitch).abs() > SHAPE_REFRESH_SEMITONES
            || (formant_oct - self.shape_formant_oct).abs() > 0.015
            || self.shape_pitch.is_nan()
        {
            let upper = p.register_break > 0 && ctl.note >= p.register_break;
            self.refresh_shape(f0, upper, formant_oct);
            self.shape_pitch = pitch;
            self.shape_formant_oct = formant_oct;
        }

        let blip = p.blip * art.strength * (-art.since_attack / (2.0 * p.attack_ms / 1000.0).max(1e-3)).exp();
        let t =
            timbre(&p, drive, p.bite_brightness * bend.max(0.0) + p.vibrato_bright * vibrato + blip, self.brass_gain);
        let chiff = 1.0 + 3.0 * p.chiff * (0.3 + 0.7 * art.strength) * (-art.since_attack / CHIFF_S).exp();
        let bell = if p.bell_chiff > 0.0 {
            1.0 + p.bell_chiff
                * (0.35 + 0.65 * art.strength)
                * (-art.since_attack / (p.bell_decay_ms / 1000.0).max(1e-3)).exp()
        } else {
            1.0
        };
        let (shim_odd, shim_even) = if p.shimmer_depth > 0.0 && p.shimmer_hz > 0.0 {
            self.shimmer_phase = (self.shimmer_phase + p.shimmer_hz * block_s).fract();
            let (s, c) = (std::f32::consts::TAU * self.shimmer_phase).sin_cos();
            (1.0 + p.shimmer_depth * s, 1.0 + p.shimmer_depth * c)
        } else {
            (1.0, 1.0)
        };
        let loud = t.gain * db_gain(level_drift * p.jitter_db) * self.norm * p.gain;

        let sounding = if loud > 0.0 { self.partials } else { 0 };
        let inv = 1.0 / n as f32;
        let mut qn = 1.0;
        for k in 0..MAX_PARTIALS {
            let target = if k < sounding {
                let mut a = loud * self.shape[k] * qn;
                if t.brass > 0.0 {
                    a *= (self.ln_n[k] * t.brass).exp();
                }
                if k == 1 {
                    a *= chiff;
                }
                if bell > 1.0 && (2..=6).contains(&k) {
                    a *= bell;
                }
                if p.shimmer_depth > 0.0 {
                    a *= if k % 2 == 0 { shim_odd } else { shim_even };
                }
                a
            } else {
                0.0
            };
            qn *= t.q;
            self.target[k] = target;
            self.step[k] = (target - self.amp[k]) * inv;
        }
        self.active = self.active.max(sounding);
        let sub_amp = if p.sub_level > 0.0 && sounding > 0 && 0.5 * f0 >= 24.0 {
            loud * self.shape[0] * p.sub_level
        } else {
            0.0
        };

        // Breath noise: turbulence grows steeply with flow and with register.
        let flow = breath.powf(p.noise_breath_exp);
        let burst = p.tongue_noise
            * art.strength
            * breath.powf(p.tongue_breath_exp)
            * (-art.since_attack / (p.tongue_ms / 1000.0).max(1e-3)).exp();
        let noise =
            (p.noise_level * flow * rel.powf(p.noise_pitch_exp).clamp(0.25, 4.0) + burst + slur_noise * breath.sqrt())
                * self.noise_env
                * NOISE_GAIN
                * p.gain;
        let center = (p.noise_hz * rel.powf(p.noise_track)).min(sr * 0.45);
        let cutoff = p.cutoff_hz * rel.powf(p.cutoff_track);

        Block {
            sounding,
            dt: f0 * self.follower.ratio() / sr,
            sub_amp,
            fade: [fade_from, self.fade_gain],
            noise: [noise * (1.0 - p.noise_harmonic), noise * p.noise_harmonic],
            noise_bp: SvfCoeffs::new(center, p.noise_q, sr, FilterMode::BandPass),
            comb_delay: (sr / f0).min((self.comb.len() - 3) as f32),
            comb_lp: (-std::f32::consts::TAU * cutoff.min(sr * 0.45) / sr).exp(),
        }
    }

    fn synth(&mut self, b: &Block, out: &mut [f32], right: &mut [f32]) {
        let n = out.len();
        let inv = 1.0 / n as f32;
        let ddt = (b.dt - self.dt) * inv;
        let dsub = (b.sub_amp - self.sub_amp) * inv;
        let sub_on = b.sub_amp > 0.0 || self.sub_amp > 0.0;
        let dn = [(b.noise[0] - self.noise_amp[0]) * inv, (b.noise[1] - self.noise_amp[1]) * inv];
        let loudness = noise_gain(self.sr);
        let noise_on = b.noise.iter().chain(self.noise_amp.iter()).any(|a| *a > 0.0);
        let active = self.active;
        let comb_norm = (1.0 - COMB_FEEDBACK * COMB_FEEDBACK).sqrt();
        let room = self.profile.room;
        let width = self.profile.stereo_width.clamp(0.0, 1.0) * 0.35;
        let fading = self.fade_active > 0 && b.fade[0] > 0.0;
        let fade_step = (b.fade[1] - b.fade[0]) * inv;

        for (i, sample) in out.iter_mut().enumerate() {
            let mut y = 0.0;
            let mut y_side = 0.0;
            if fading {
                let g = b.fade[0] + fade_step * (i + 1) as f32;
                y +=
                    g * harmonic_sum(self.fade_phase, &self.fade_amp[..self.fade_active], &self.phase_c, &self.phase_s);
                self.fade_phase += self.fade_dt;
                if self.fade_phase >= 1.0 {
                    self.fade_phase -= 1.0;
                }
            }
            if active > 0 {
                let dt = self.dt + ddt * (i + 1) as f32;
                let (s1, c1) = (std::f32::consts::TAU * self.phase).sin_cos();
                let two_c = 2.0 * c1;
                // Chebyshev recurrence: sin/cos of k·θ from those of (k-1)·θ and (k-2)·θ.
                let (mut s_prev, mut s) = (0.0f32, s1);
                let (mut c_prev, mut c) = (1.0f32, c1);
                for k in 0..active {
                    self.amp[k] += self.step[k];
                    let p_val = self.amp[k] * (s * self.phase_c[k] + c * self.phase_s[k]);
                    y += p_val;
                    if width > 0.0 && k > 0 {
                        y_side += if k % 2 == 1 { p_val } else { -p_val };
                    }
                    (s_prev, s) = (s, two_c * s - s_prev);
                    (c_prev, c) = (c, two_c * c - c_prev);
                }
                self.phase += dt;
                if self.phase >= 1.0 {
                    self.phase -= 1.0;
                }
            }
            if sub_on {
                let dt = self.dt + ddt * (i + 1) as f32;
                self.sub_amp += dsub;
                y += self.sub_amp * (std::f32::consts::TAU * self.sub_phase).sin();
                self.sub_phase += 0.5 * dt;
                if self.sub_phase >= 1.0 {
                    self.sub_phase -= 1.0;
                }
            }
            if noise_on {
                self.noise_amp[0] += dn[0];
                self.noise_amp[1] += dn[1];
                let white = self.white() * loudness;
                y += self.noise_bp.tick(white, &b.noise_bp) * self.noise_amp[0];
                let resonated = self.comb_tick(white, b.comb_delay) * comb_norm;
                self.comb_lp = flush(resonated + (self.comb_lp - resonated) * b.comb_lp);
                let x = self.comb_lp;
                let hp = x - self.dc.0 + 0.995 * self.dc.1;
                self.dc = (x, flush(hp));
                y += hp * self.noise_amp[1];
            }
            let clean = if y.is_finite() { y } else { 0.0 };
            let (mut l, mut r) = self.room.tick(clean, room);
            if width > 0.0 && y_side.is_finite() {
                let side = y_side * width;
                l += side;
                r -= side;
            }
            // Linked limiter: one gain for both channels keeps the image stable.
            self.limit_env = l.abs().max(r.abs()).max(LIMIT + (self.limit_env - LIMIT) * self.limit_release);
            let gain = LIMIT / self.limit_env;
            *sample = l * gain;
            right[i] = r * gain;
        }

        // Land exactly on the targets so ramps never leave residue.
        self.dt = b.dt;
        self.sub_amp = b.sub_amp;
        self.noise_amp = b.noise;
        self.amp = self.target;
        self.active = b.sounding;
        if b.fade[1] == 0.0 {
            self.fade_active = 0;
        }
    }

    /// Partial shape for this pitch: source slope × spectral envelope × band limit.
    /// Normalized so full drive without brassiness reaches `TARGET_RMS`.
    fn refresh_shape(&mut self, f0: f32, upper: bool, formant_oct: f32) {
        let s = partial_shape(&self.profile, f0, upper, formant_oct, self.sr, &self.ln_n, &mut self.shape);
        (self.partials, self.norm, self.brass_gain) = (s.partials, s.norm, s.brass_gain);
    }

    /// Returns (pitch drift, level drift), each with roughly unit variance.
    fn drift(&mut self, block_s: f32) -> (f32, f32) {
        let mut pitch = 0.0;
        let mut level = 0.0;
        for (k, &(hz, weight)) in DRIFT.iter().enumerate() {
            let a = 1.0 - (-std::f32::consts::TAU * hz * block_s).exp();
            let scale = 3f32.sqrt() * ((2.0 - a) / a).sqrt();
            let x = self.white() * scale;
            self.pitch_drift[k] += (x - self.pitch_drift[k]) * a;
            let x = self.white() * scale;
            self.level_drift[k] += (x - self.level_drift[k]) * a;
            pitch += self.pitch_drift[k] * weight;
            level += self.level_drift[k] * weight;
        }
        (pitch, level)
    }

    #[inline]
    fn comb_tick(&mut self, input: f32, delay: f32) -> f32 {
        let len = self.comb.len();
        let whole = delay as usize;
        let frac = delay - whole as f32;
        let i0 = (self.comb_idx + len - whole) % len;
        let i1 = (i0 + len - 1) % len;
        let delayed = self.comb[i0] + (self.comb[i1] - self.comb[i0]) * frac;
        let y = flush(input + delayed * COMB_FEEDBACK);
        self.comb[self.comb_idx] = y;
        self.comb_idx = (self.comb_idx + 1) % len;
        y
    }

    #[inline]
    fn white(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (self.rng as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

/// Fixed spectral envelope in dB: formants, tone-hole/bell cutoff, optional low cut.
fn envelope_db(p: &Profile, f: f32, cutoff: f32, formant_scale: f32) -> f32 {
    let mut db = 0.0;
    for fm in &p.formants {
        if fm.db != 0.0 {
            let hz = if formant_scale == 1.0 { fm.hz } else { fm.hz * formant_scale };
            let x = (f / hz).log2() / fm.octaves;
            db += fm.db * (-0.5 * x * x).exp();
        }
    }
    if f > cutoff {
        db -= p.rolloff_db_oct * (f / cutoff).log2();
    }
    if p.highpass_hz > 0.0 && f < p.highpass_hz {
        db -= 12.0 * (p.highpass_hz / f).log2();
    }
    db
}

struct Shape {
    partials: usize,
    norm: f32,
    brass_gain: f32,
}

/// Σ amp[k]·sin((k+1)θ + φ_k) via the Chebyshev recurrence.
#[inline]
fn harmonic_sum(phase: f32, amp: &[f32], phase_c: &[f32; MAX_PARTIALS], phase_s: &[f32; MAX_PARTIALS]) -> f32 {
    let (s1, c1) = (std::f32::consts::TAU * phase).sin_cos();
    let two_c = 2.0 * c1;
    let (mut s_prev, mut s) = (0.0f32, s1);
    let (mut c_prev, mut c) = (1.0f32, c1);
    let mut y = 0.0;
    for (k, a) in amp.iter().enumerate() {
        y += a * (s * phase_c[k] + c * phase_s[k]);
        (s_prev, s) = (s, two_c * s - s_prev);
        (c_prev, c) = (c, two_c * c - c_prev);
    }
    y
}

/// Full-drive partial shape for pitch `f0`: source slope × spectral envelope × even-harmonic
/// cut × band limit. `norm` brings full drive without brassiness to `TARGET_RMS`.
fn partial_shape(
    p: &Profile,
    f0: f32,
    upper: bool,
    formant_oct: f32,
    sr: f32,
    ln_n: &[f32; MAX_PARTIALS],
    shape: &mut [f32; MAX_PARTIALS],
) -> Shape {
    let rel = f0 / midi_hz(p.ref_note);
    let cutoff = p.cutoff_hz * rel.powf(p.cutoff_track);
    let formant_scale = if formant_oct == 0.0 { 1.0 } else { formant_oct.exp2() };
    let f_max = MAX_PARTIAL_HZ.min(sr * 0.45);
    let even_db = if upper { p.even_db_upper } else { p.even_db };
    let (mut power, mut brass_power, mut partials) = (0.0, 0.0, 0);
    for k in 0..MAX_PARTIALS {
        let f = (k + 1) as f32 * f0;
        if f >= f_max {
            shape[k] = 0.0;
            continue;
        }
        let mut db = envelope_db(p, f, cutoff, formant_scale);
        if k % 2 == 1 && even_db != 0.0 {
            db += even_db * (1.0 - smoothstep((f / cutoff - 0.7) / 0.7));
        }
        let band = 1.0 - smoothstep((f - 0.75 * f_max) / (0.25 * f_max));
        let a = (-p.slope * ln_n[k]).exp() * db_gain(db) * band;
        shape[k] = a;
        power += a * a * 0.5;
        let ff = a * (ln_n[k] * p.brass_amount).exp();
        brass_power += ff * ff * 0.5;
        partials = k + 1;
    }
    Shape {
        partials,
        norm: if power > 0.0 { TARGET_RMS / power.sqrt() } else { 0.0 },
        brass_gain: if power > 0.0 { (brass_power / power).sqrt() } else { 1.0 },
    }
}

struct Timbre {
    /// Per-harmonic brightness factor: harmonic n scales with q^(n-1).
    q: f32,
    /// Brassiness tilt exponent: harmonic n scales with n^brass.
    brass: f32,
    /// Level of the fundamental relative to full drive, before `norm`.
    gain: f32,
}

/// Worman power law plus brassiness for a given drive; `extra` adds brightness (bite, blip).
fn timbre(p: &Profile, drive: f32, extra: f32, brass_gain: f32) -> Timbre {
    let bright = (p.soft_brightness + (1.0 - p.soft_brightness) * drive + extra).clamp(0.0, 1.0);
    let brass = if p.brass_amount > 0.0 {
        smoothstep((drive - p.brass_threshold) / (1.0 - p.brass_threshold).max(1e-3)) * p.brass_amount
    } else {
        0.0
    };
    // Steepening moves energy upward more than it adds: give back half the level gain (in dB).
    let comp = if brass > 0.0 { brass_gain.powf(-0.5 * brass / p.brass_amount) } else { 1.0 };
    Timbre { q: bright.powf(p.kappa), brass, gain: drive.powf(p.loudness_exp) * comp }
}

/// Sustained-note spectrum exactly as the engine renders it (no articulation, drift, or room),
/// computed without rendering audio. Used to fit profiles to recordings.
#[derive(Debug, Clone)]
pub struct SteadyModel {
    pub f0: f32,
    shape: [f32; MAX_PARTIALS],
    ln_n: [f32; MAX_PARTIALS],
    partials: usize,
    norm: f32,
    brass_gain: f32,
}

impl SteadyModel {
    pub fn new(p: &Profile, note: u8, sample_rate: f32) -> Self {
        let f0 = midi_hz(note as f32);
        let mut ln_n = [0.0; MAX_PARTIALS];
        for (k, v) in ln_n.iter_mut().enumerate() {
            *v = ((k + 1) as f32).ln();
        }
        let mut shape = [0.0; MAX_PARTIALS];
        let upper = p.register_break > 0 && note >= p.register_break;
        let s = partial_shape(p, f0, upper, 0.0, sample_rate, &ln_n, &mut shape);
        Self { f0, shape, ln_n, partials: s.partials, norm: s.norm, brass_gain: s.brass_gain }
    }

    /// Partial amplitudes at `breath` (0..=127, after breath zero). Overwrites `out`.
    pub fn amplitudes(&self, p: &Profile, breath: f32, out: &mut Vec<f32>) {
        let drive = (breath / 127.0).clamp(0.0, 1.0).powf(p.breath_curve);
        let t = timbre(p, drive, 0.0, self.brass_gain);
        let loud = t.gain * self.norm * p.gain;
        out.clear();
        let mut qn = 1.0;
        for k in 0..self.partials {
            out.push(loud * self.shape[k] * qn * (self.ln_n[k] * t.brass).exp());
            qn *= t.q;
        }
    }
}

/// Amplitude dip and noise burst during a slur; both peak `slur_ms` after the key change.
fn slur_shape(p: &Profile, art: &Articulation) -> (f32, f32) {
    if art.phase != Phase::Slur {
        return (0.0, 0.0);
    }
    let x = art.since / (p.slur_ms / 1000.0).max(1e-3);
    let bump = x * (1.0 - x).exp();
    let semitones = art.interval.unsigned_abs();
    let leap = semitones as f32 > STEP_SEMITONES;
    let extra = match semitones {
        12.. => p.octave_dip,
        _ if leap => p.leap_dip,
        _ => 0.0,
    };
    let noise = p.slur_noise * if leap { 2.0 } else { 1.0 };
    ((p.slur_dip + extra).clamp(0.0, MAX_DIP) * bump, noise * bump)
}

#[inline]
fn db_gain(db: f32) -> f32 {
    (db * (std::f32::consts::LN_10 / 20.0)).exp()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrument::PROFILES;

    #[test]
    fn steady_model_matches_the_rendered_engine() {
        for p in PROFILES {
            // No scoop: the engine re-evaluates the envelope only after > 3 cents of pitch motion.
            let quiet = Profile {
                room: 0.0,
                jitter_cents: 0.0,
                jitter_db: 0.0,
                breath_pitch_cents: 0.0,
                scoop_cents: 0.0,
                ..*p
            };
            let (note, breath) = (p.ref_note as u8, 90.0);
            let mut inst = SpectralInstrument::new(48_000.0, &quiet);
            inst.perf.midi(0xb0, 2, breath as u8);
            inst.perf.midi(0x90, note, 100);
            let mut buf = vec![0.0; 96_000];
            inst.render(&mut buf);
            let mut model = Vec::new();
            SteadyModel::new(&quiet, note, 48_000.0).amplitudes(&quiet, breath, &mut model);
            for (k, m) in model.iter().enumerate().take(inst.partials) {
                assert!((inst.target[k] - m).abs() <= 1e-4 + 1e-3 * m, "{} H{}", p.name, k + 1);
            }
        }
    }

    #[test]
    fn partials_stay_below_the_band_limit() {
        for p in PROFILES {
            for sr in [44_100.0, 48_000.0, 96_000.0] {
                let mut inst = SpectralInstrument::new(sr, p);
                for note in [30.0, 60.0, 96.0, 110.0] {
                    let f0 = midi_hz(note);
                    inst.refresh_shape(f0, false, 0.0);
                    let top = inst.partials as f32 * f0;
                    assert!(top < MAX_PARTIAL_HZ.min(sr * 0.45), "{} note {note}: {top} Hz", p.name);
                    assert!(inst.partials >= 1 && inst.norm.is_finite());
                }
            }
        }
    }
}
