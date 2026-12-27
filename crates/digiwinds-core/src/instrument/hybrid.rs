//! Signature Hybrid Engine: physical waveguide exciter + bore fused with a dynamic spectral
//! body, subtone air-rush, reed-baffle bark waveshaping, and throat growl.
//!
//! Why virtual saxophones and solo acoustic leads usually disappoint wind players:
//! 1. Sampled libraries crossfade static `pp / mf / ff` recordings; they cannot follow the
//!    instantaneous nonlinear coupling of reed, mouth cavity, and air column within one breath.
//! 2. Pure spectral models have rich harmonic formants, but their slurs and attacks are scripted
//!    envelopes rather than two standing waves genuinely fighting in a bore.
//! 3. Pure 1D waveguides get attacks, slurs, and reed beating right by physics, yet a 1D delay
//!    line lacks the 3D bell radiation, mouth-cavity formant shift, smoky subtone air-rush at
//!    `pp`, and asymmetric baffle/reed-slap bark at `ff`.
//!
//! [`HybridInstrument`] runs a full [`WaveguideInstrument`] and [`SpectralInstrument`] in lockstep
//! from the same MIDI stream (dry inside, sharing one final stereo [`Room`] + linked limiter),
//! then weaves them together dynamically per sample:
//! - **Attack & slur transient crossfade**: Physical waveguide energy leads every tongued attack
//!   and slurred interval so reed-bite and bore-regime transitions feel alive under the fingers,
//!   blooming seamlessly into the warm 3D spectral body on the sustain.
//! - **Subtone air-rush (`pp` whisper)**: At low breath (`drive < 0.35`), a warm bore-colored
//!   embouchure air stream sits right next to the fundamental (a smoky
//!   subtone), then automatically tucks out of the way as the reed seals at `mf–ff`.
//! - **High-baffle reed bark (`ff` edge)**: Above `bark_threshold`, asymmetric baffle saturation
//!   with DC blocking and post-emphasis adds even+odd reed-slap bite without harsh clipping.
//! - **Jaw-vibrato throat growl**: Fast lip/bite motion (or downward bend) introduces gritty
//!   vocal-cord intermodulation (~72 Hz) against the tone.
//!
//! The hybrid sounds people play are the documents in `sounds/`. The instruments below are what those
//! started from; only the tests and examples of this crate use them.

use super::articulation::{smoothstep, Phase};
use super::profile::{Formant, Profile, ALTO_SAX, BASSOON, CLARINET, FLUTE, FRENCH_HORN, OBOE, TENOR_SAX, TRUMPET};
use super::room::Room;
use super::spectral::SpectralInstrument;
use super::waveguide::parts::noise_gain;
use super::waveguide::{
    WaveguideInstrument, WgProfile, DW_WG_BOWED_VIOLA, DW_WG_SHAKUHACHI, TUNE_POINTS, WG_ALTO_SAX, WG_BASSOON,
    WG_CLARINET, WG_FRENCH_HORN, WG_OBOE, WG_TENOR_SAX, WG_TRUMPET,
};
use crate::perform::Control;
use crate::synth::{flush, midi_hz, FilterMode, Svf, SvfCoeffs};

const BLOCK: usize = 16;
const LIMIT: f32 = 0.9;
const LIMIT_RELEASE_S: f32 = 0.08;
const VIBRATO_SPLIT_HZ: f32 = 1.5;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HybridProfile {
    pub id: &'static str,
    pub name: &'static str,
    pub wg: WgProfile,
    pub sp: Profile,

    /// Steady-state waveguide share (`0..1`) at soft (`pp`) and full (`ff`) breath; the rest is
    /// the spectral body.
    pub wg_mix_soft: f32,
    pub wg_mix_full: f32,
    /// How firmly the spectral body keeps in step with the waveguide (`0..1`). At 0 each plays its
    /// own pitch, and a few cents between them make held notes beat.
    pub lock: f32,
    /// Extra waveguide dominance (`0..1`) during attacks and slurs, and its decay time (`ms`).
    pub transient_wg_boost: f32,
    pub transient_ms: f32,

    /// Subtone unsealed-reed air rush at soft breath (`0` = off), bandpass center (`Hz`), Q, and
    /// pitch tracking (`0..1`). Automatically fades down as breath rises into full reed seal.
    pub subtone_air: f32,
    pub subtone_hz: f32,
    pub subtone_q: f32,
    pub subtone_track: f32,

    /// Asymmetric reed-slap / high-baffle saturation above `bark_threshold` (`0..1`).
    pub bark_threshold: f32,
    pub bark_drive: f32,
    pub bark_asym: f32,
    pub bark_mix: f32,
    pub bark_tone_hz: f32,

    /// Vocal-cord throat growl (`0..1`) engaged by fast jaw vibrato or deep downward lip bend.
    pub growl_bite: f32,
    pub growl_hz: f32,

    /// Final stereo room blend and master trim.
    pub room: f32,
    pub gain: f32,
}

#[derive(Debug, Clone)]
pub struct HybridInstrument {
    /// The part played when the instrument is used on its own.
    pub perf: crate::synth::Performance,
    sr: f32,
    profile: HybridProfile,
    wg: WaveguideInstrument,
    sp: SpectralInstrument,
    subtone_bp: Svf,
    bark_bp: Svf,
    bark_dc: [(f32, f32); 2],
    growl_phase: f32,
    bend_slow: f32,
    transient_env: f32,
    rng: u32,
    wg_l: [f32; BLOCK],
    wg_r: [f32; BLOCK],
    sp_l: [f32; BLOCK],
    sp_r: [f32; BLOCK],
    room: Room,
    limit_env: f32,
    limit_release: f32,
}

impl HybridInstrument {
    pub fn new(sample_rate: f32, profile: &HybridProfile) -> Self {
        let sr = sample_rate.max(1.0);
        let wg_dry = WgProfile { room: 0.0, ..profile.wg };
        let sp_dry = Profile { room: 0.0, ..profile.sp };
        Self {
            perf: crate::synth::Performance::default(),
            sr,
            profile: *profile,
            wg: WaveguideInstrument::new(sr, &wg_dry),
            sp: SpectralInstrument::new(sr, &sp_dry),
            subtone_bp: Svf::default(),
            bark_bp: Svf::default(),
            bark_dc: [(0.0, 0.0); 2],
            growl_phase: 0.0,
            bend_slow: 0.0,
            transient_env: 0.0,
            rng: 0x6d2b_79f5,
            wg_l: [0.0; BLOCK],
            wg_r: [0.0; BLOCK],
            sp_l: [0.0; BLOCK],
            sp_r: [0.0; BLOCK],
            room: Room::new(sr),
            limit_env: LIMIT,
            limit_release: (-1.0 / (LIMIT_RELEASE_S * sr)).exp(),
        }
    }

    pub fn profile(&self) -> &HybridProfile {
        &self.profile
    }

    pub fn set_profile(&mut self, profile: &HybridProfile) {
        self.profile = *profile;
        self.wg.set_profile(&WgProfile { room: 0.0, ..profile.wg });
        self.sp.set_profile(&Profile { room: 0.0, ..profile.sp });
    }

    pub fn midi(&mut self, status: u8, d1: u8, d2: u8) {
        self.perf.midi(status, d1, d2);
    }

    pub fn set_breath_floor(&mut self, floor: u8) {
        self.perf.set_breath_floor(floor);
    }

    pub fn set_controller(&mut self, cfg: crate::synth::ControllerConfig) {
        self.perf.set_controller(cfg);
    }

    pub fn reset(&mut self) {
        self.perf.reset();
        self.clear();
    }

    /// Silences the sound itself, leaving the part it plays alone.
    pub fn clear(&mut self) {
        self.wg.clear();
        self.sp.clear();
        self.subtone_bp.reset();
        self.bark_bp.reset();
        self.bark_dc = [(0.0, 0.0); 2];
        self.growl_phase = 0.0;
        self.bend_slow = 0.0;
        self.transient_env = 0.0;
        self.room.reset();
        self.limit_env = LIMIT;
    }

    pub fn render(&mut self, out: &mut [f32]) {
        for chunk in out.chunks_mut(BLOCK) {
            let mut right = [0.0f32; BLOCK];
            let r = &mut right[..chunk.len()];
            let ctl = self.perf.part.tick(chunk.len() as f32 / self.sr);
            self.render_block(&ctl, chunk, r);
            for (l, rv) in chunk.iter_mut().zip(r.iter()) {
                *l = 0.5 * (*l + *rv);
            }
        }
    }

    pub fn render_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.chunks_mut(BLOCK).zip(right.chunks_mut(BLOCK)) {
            let ctl = self.perf.part.tick(l.len() as f32 / self.sr);
            self.render_block(&ctl, l, r);
        }
    }

    /// One control block (at most 16 frames). Both branches hear the same tick of the same part.
    pub fn render_block(&mut self, ctl: &Control, left: &mut [f32], right: &mut [f32]) {
        let n = left.len().min(right.len());
        if n == 0 {
            return;
        }
        let p = &self.profile.clone();
        let sr = self.sr;
        let loudness = noise_gain(sr);
        let block_s = n as f32 / sr;

        self.wg.render_block(ctl, &mut self.wg_l[..n], &mut self.wg_r[..n]);
        self.sp.follow(self.wg_l[..n].iter().zip(&self.wg_r[..n]).map(|(l, r)| 0.5 * (l + r)), p.lock, ctl.art.since);
        self.sp.render_block(ctl, &mut self.sp_l[..n], &mut self.sp_r[..n]);

        let gate = ctl.gate;
        let breath = (ctl.breath / 127.0).clamp(0.0, 1.0);
        let drive = breath.powf(p.sp.breath_curve);
        let art = ctl.art.for_break(p.sp.register_break);

        // Physical transient priority: attacks and slurs spotlight the waveguide's real bore physics.
        let t_tau = (p.transient_ms / 1000.0).max(0.005);
        if matches!(art.phase, Phase::Attack | Phase::Slur) && art.since < 0.012 {
            let trig = if art.phase == Phase::Attack {
                0.55 + 0.45 * art.strength
            } else {
                0.65 + 0.35 * (art.interval.abs() as f32 / 12.0).min(1.0)
            };
            self.transient_env = self.transient_env.max(trig);
        } else {
            self.transient_env *= (-block_s / t_tau).exp();
            if self.transient_env < 1e-4 {
                self.transient_env = 0.0;
            }
        }

        let base_wg = p.wg_mix_soft + (p.wg_mix_full - p.wg_mix_soft) * drive;
        let wg_share = (base_wg + p.transient_wg_boost * self.transient_env).clamp(0.0, 1.0);
        let sp_share = 1.0 - 0.72 * wg_share;

        let bend = ctl.bend_semitones(p.sp.bend_range);
        self.bend_slow += (bend - self.bend_slow) * (1.0 - (-std::f32::consts::TAU * VIBRATO_SPLIT_HZ * block_s).exp());
        let vibrato = bend - self.bend_slow;

        // Subtone air-rush: peaks around soft-to-mp breath (breath ≈ 0.16..0.28), then seals away at mf-ff!
        let f0 = midi_hz(ctl.pitch + bend);
        let rel = (f0 / midi_hz(p.sp.ref_note)).clamp(0.25, 4.0);
        let subtone_bell = breath.sqrt() * (1.0 - smoothstep((breath - 0.14) / 0.42)) * 0.75 + breath * 0.18;
        let subtone_gain = if gate && p.subtone_air > 0.0 { p.subtone_air * subtone_bell } else { 0.0 };
        let subtone_coeffs = if subtone_gain > 0.0 {
            let hz = (p.subtone_hz * rel.powf(p.subtone_track)).clamp(120.0, sr * 0.42);
            SvfCoeffs::new(hz, p.subtone_q, sr, FilterMode::BandPass)
        } else {
            SvfCoeffs::OFF
        };

        // High-baffle reed bark above threshold (plus upward reed bite).
        let bark_drive_in = (drive + 0.18 * bend.max(0.0)).clamp(0.0, 1.25);
        let bark_amt = if p.bark_mix > 0.0 && bark_drive_in > p.bark_threshold {
            smoothstep((bark_drive_in - p.bark_threshold) / (1.0 - p.bark_threshold).max(0.08)) * p.bark_mix
        } else {
            0.0
        };
        let bark_g = 1.0 + p.bark_drive * (0.4 + 0.6 * drive);
        let bark_bias = p.bark_asym.tanh();
        let bark_norm = bark_g.tanh().max(0.5);
        let bark_coeffs = if bark_amt > 0.0 {
            SvfCoeffs::new(p.bark_tone_hz.clamp(400.0, sr * 0.42), 1.35, sr, FilterMode::BandPass)
        } else {
            SvfCoeffs::OFF
        };

        // Throat growl on fast lip vibrato or deep downward bend (> 0.6 st).
        let deep_lip = (-bend - 0.55).max(0.0) * 0.6;
        let growl_amt = (p.growl_bite * (vibrato.abs() * 2.0 + deep_lip) * (0.35 + 0.65 * drive)).clamp(0.0, 0.48);
        let growl_dt = p.growl_hz.max(30.0) / sr;

        for i in 0..n {
            let mut yl = self.wg_l[i] * wg_share + self.sp_l[i] * sp_share;
            let mut yr = self.wg_r[i] * wg_share + self.sp_r[i] * sp_share;

            if subtone_gain > 0.0 {
                let w = self.white() * loudness;
                // Modulate subtone air subtly by instantaneous reed/waveguide pressure so the air
                // "chuffs" with the oscillating reed cycle rather than sounding like detached white noise!
                let chuff = 1.0 + (self.wg_l[i] * 2.4).clamp(-0.55, 0.85);
                let air = self.subtone_bp.tick(w, &subtone_coeffs) * subtone_gain * chuff;
                yl += air;
                yr += air;
            }

            if bark_amt > 0.0 {
                let shape = |x: f32, dc: &mut (f32, f32)| {
                    let s = ((x * bark_g * 3.2 + p.bark_asym).tanh() - bark_bias) / (bark_norm * 2.4);
                    let hp = s - dc.0 + 0.995 * dc.1;
                    *dc = (s, flush(hp));
                    hp
                };
                let bl = shape(yl, &mut self.bark_dc[0]);
                let br = shape(yr, &mut self.bark_dc[1]);
                let edge = self.bark_bp.tick(0.5 * (bl + br), &bark_coeffs) * 0.65;
                yl = yl * (1.0 - 0.45 * bark_amt) + (bl + edge) * bark_amt;
                yr = yr * (1.0 - 0.45 * bark_amt) + (br + edge) * bark_amt;
            }

            if growl_amt > 0.0 {
                let m = 1.0 - growl_amt * (0.5 + 0.5 * (std::f32::consts::TAU * self.growl_phase).sin());
                self.growl_phase = (self.growl_phase + growl_dt).fract();
                yl *= m;
                yr *= m;
            }

            let mono_mid = 0.5 * (yl + yr) * p.gain;
            let side = 0.5 * (yl - yr) * p.gain;
            let (mut rl, mut rr) = self.room.tick(if mono_mid.is_finite() { mono_mid } else { 0.0 }, p.room);
            if side.is_finite() {
                rl += side;
                rr -= side;
            }
            self.limit_env = rl.abs().max(rr.abs()).max(LIMIT + (self.limit_env - LIMIT) * self.limit_release);
            let g = LIMIT / self.limit_env;
            left[i] = rl * g;
            right[i] = rr * g;
        }
    }

    #[inline]
    fn white(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (self.rng as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

// ============================================================================
// 6 Signature DigiWinds Hybrid Instruments (`dw-*`)
// ============================================================================

const TENOR_S: f32 = 0.749;

/// FLAGSHIP SAXOPHONE — `dw-midnight-sax`: Smoky Vintage Tenor Saxophone.
/// Built from a saxophonist's perspective rather than static sample matching:
/// - `pp`: Unsealed-reed warm subtone air-rush (`chuffed` by the reed wave) + dark round fundamental;
/// - `mf`: Rich brass-neck & bell chest resonance (`295 Hz` + `1.48 kHz` vocal core), liquid `16 ms`
///   tone-hole step slurs, natural shallow octave key jumps, and anti-phase jaw vibrato;
/// - `ff`: Asymmetric reed-slap bark at `2.35 kHz` + throat growl on bite.
pub static DW_MIDNIGHT_SAX: HybridProfile = HybridProfile {
    id: "dw-midnight-sax",
    name: "dw-midnight-sax · Soul Tenor Sax",
    wg: WgProfile {
        id: "dw-midnight-sax",
        name: "dw-midnight-sax · Soul Tenor Sax",
        pressure_soft: 0.405,
        pressure_full: 0.575,
        breath_curve: 0.68,
        zeta: 0.88,
        zeta_soft: 0.24,
        reed_hz_soft: 2100.0 * TENOR_S,
        reed_q_soft: 2.35,
        vibrato_zeta: -0.18,
        turbulence: 0.014,
        air: 0.016,
        air_hz: 2400.0,
        tongue_ms: 12.5,
        scoop_cents: 24.0,
        scoop_ms: 38.0,
        bend_range: 2.5,
        dynamics_db: 15.0,
        tilt_hz_soft: 780.0,
        tilt_hz_full: 9600.0,
        gain: 1.85,
        ..WG_TENOR_SAX
    },
    sp: Profile {
        id: "dw-midnight-sax",
        name: "dw-midnight-sax · Soul Tenor Sax",
        ref_note: 55.0,
        slope: 0.76,
        register_break: 60,
        formants: [
            Formant { hz: 295.0, db: 14.2, octaves: 0.62 },
            Formant { hz: 1480.0, db: 8.8, octaves: 0.52 },
            Formant { hz: 2520.0, db: 5.8, octaves: 0.34 },
        ],
        cutoff_hz: 2750.0,
        cutoff_track: 0.30,
        rolloff_db_oct: 8.2,
        breath_curve: 0.66,
        loudness_exp: 1.48,
        soft_brightness: 0.04,
        kappa: 0.92,
        brass_threshold: 0.66,
        brass_amount: 0.78,
        bite_brightness: 0.42,
        vibrato_level_db: -8.6,
        vibrato_bright: -0.14,
        blip: 0.16,
        noise_level: 0.042,
        noise_breath_exp: 1.15,
        noise_pitch_exp: 0.05,
        noise_hz: 2250.0,
        noise_q: 0.85,
        noise_harmonic: 0.58,
        attack_ms: 11.5,
        attack_drive_exp: 2.1,
        accent_db: 3.1,
        accent_ms: 88.0,
        scoop_cents: 24.0,
        scoop_ms: 38.0,
        slur_ms: 15.5,
        slur_dip: 0.24,
        leap_dip: 0.40,
        octave_dip: -0.22,
        octave_seed: 0.68,
        release_ms: 52.0,
        breath_pitch_cents: -6.5,
        bend_range: 2.5,
        formant_breath_oct: 0.18,
        shimmer_depth: 0.06,
        shimmer_hz: 4.9,
        stereo_width: 0.26,
        gain: 0.92,
        ..TENOR_SAX
    },
    wg_mix_soft: 0.38,
    wg_mix_full: 0.56,
    lock: 0.0,
    transient_wg_boost: 0.34,
    transient_ms: 52.0,
    subtone_air: 0.115,
    subtone_hz: 1550.0,
    subtone_q: 0.95,
    subtone_track: 0.40,
    bark_threshold: 0.58,
    bark_drive: 2.6,
    bark_asym: 0.24,
    bark_mix: 0.46,
    bark_tone_hz: 2350.0,
    growl_bite: 0.34,
    growl_hz: 71.0,
    room: 0.24,
    gain: 0.85,
};

/// Searing High-Baffle Fusion Alto Sax (`dw-alto-cry`): a bright lead alto with
/// wide `±3 st` lip-scoop authority, vocal `1.95 / 3.1 kHz` projection ring, fast snappy tonguing,
/// and electric high-baffle reed cry when pushed past `mf`.
pub static DW_ALTO_CRY: HybridProfile = HybridProfile {
    id: "dw-alto-cry",
    name: "dw-alto-cry · High-Baffle Alto",
    wg: WgProfile {
        id: "dw-alto-cry",
        name: "dw-alto-cry · High-Baffle Alto",
        pressure_soft: 0.41,
        pressure_full: 0.585,
        breath_curve: 0.64,
        zeta: 0.90,
        zeta_soft: 0.28,
        vibrato_zeta: -0.20,
        tongue_ms: 10.5,
        scoop_cents: 32.0,
        scoop_ms: 36.0,
        bend_range: 3.0,
        dynamics_db: 14.2,
        tilt_hz_soft: 1150.0,
        tilt_hz_full: 14500.0,
        gain: 2.05,
        ..WG_ALTO_SAX
    },
    sp: Profile {
        id: "dw-alto-cry",
        name: "dw-alto-cry · High-Baffle Alto",
        ref_note: 62.0,
        slope: 0.68,
        register_break: 65,
        formants: [
            Formant { hz: 410.0, db: 10.5, octaves: 0.58 },
            Formant { hz: 1960.0, db: 11.4, octaves: 0.44 },
            Formant { hz: 3120.0, db: 8.6, octaves: 0.30 },
        ],
        cutoff_hz: 4400.0,
        cutoff_track: 0.32,
        rolloff_db_oct: 7.8,
        breath_curve: 0.60,
        loudness_exp: 1.36,
        soft_brightness: 0.08,
        kappa: 0.98,
        brass_threshold: 0.52,
        brass_amount: 0.88,
        bite_brightness: 0.48,
        vibrato_level_db: -8.8,
        vibrato_bright: -0.16,
        blip: 0.22,
        attack_ms: 9.8,
        attack_drive_exp: 1.95,
        accent_db: 3.6,
        accent_ms: 72.0,
        scoop_cents: 32.0,
        scoop_ms: 36.0,
        slur_ms: 13.5,
        bend_range: 3.0,
        formant_breath_oct: 0.22,
        shimmer_depth: 0.07,
        shimmer_hz: 5.4,
        stereo_width: 0.28,
        gain: 0.88,
        ..ALTO_SAX
    },
    wg_mix_soft: 0.35,
    wg_mix_full: 0.54,
    lock: 0.0,
    transient_wg_boost: 0.36,
    transient_ms: 44.0,
    subtone_air: 0.075,
    subtone_hz: 1950.0,
    subtone_q: 1.05,
    subtone_track: 0.42,
    bark_threshold: 0.46,
    bark_drive: 3.2,
    bark_asym: 0.28,
    bark_mix: 0.56,
    bark_tone_hz: 2950.0,
    growl_bite: 0.42,
    growl_hz: 76.0,
    room: 0.24,
    gain: 0.68,
};

/// Chest-Rattling Low-A Baritone Sax (`dw-bari-growl`): a big
/// baritone sax—velvety woody purr at `pp`, massive brass bell punch + sub-harmonic weight + raspy
/// reed bark when you dig in on the low end.
pub static DW_BARI_GROWL: HybridProfile = HybridProfile {
    id: "dw-bari-growl",
    name: "dw-bari-growl · Low-A Baritone Sax",
    wg: WgProfile {
        id: "dw-bari-growl",
        name: "dw-bari-growl · Low-A Baritone Sax",
        low_note: 33,
        high_note: 70,
        ref_note: 46.0,
        register_break: 53,
        loss_hz: 2150.0,
        apex_hz: 360.0,
        apex_damp_hz: 680.0,
        reed_hz: 4200.0,
        reed_hz_soft: 1400.0,
        reed_q_soft: 2.2,
        tongue_ms: 15.0,
        scoop_cents: 16.0,
        scoop_ms: 34.0,
        radiation_hz: 860.0,
        tilt_hz_soft: 580.0,
        tilt_hz_full: 7800.0,
        tune: [-2.0, -2.0, -2.5, -3.5, -2.5, -0.5, 2.0, 7.5, 16.0, 18.0, 18.0, 18.0, 18.0, 18.0],
        body: [
            Formant { hz: 195.0, db: 9.5, octaves: 0.72 },
            Formant { hz: 680.0, db: -5.5, octaves: 0.65 },
            Formant { hz: 2150.0, db: 7.5, octaves: 0.85 },
        ],
        gain: 1.95,
        ..WG_TENOR_SAX
    },
    sp: Profile {
        id: "dw-bari-growl",
        name: "dw-bari-growl · Low-A Baritone Sax",
        ref_note: 46.0,
        slope: 0.68,
        register_break: 53,
        formants: [
            Formant { hz: 205.0, db: 14.5, octaves: 0.64 },
            Formant { hz: 1080.0, db: 8.5, octaves: 0.56 },
            Formant { hz: 2120.0, db: 6.4, octaves: 0.36 },
        ],
        cutoff_hz: 2050.0,
        cutoff_track: 0.36,
        rolloff_db_oct: 8.6,
        breath_curve: 0.64,
        loudness_exp: 1.50,
        soft_brightness: 0.06,
        kappa: 0.96,
        brass_threshold: 0.58,
        brass_amount: 0.95,
        bite_brightness: 0.38,
        vibrato_level_db: -7.2,
        vibrato_bright: -0.12,
        attack_ms: 13.5,
        accent_db: 3.4,
        accent_ms: 82.0,
        sub_level: 0.14,
        formant_breath_oct: 0.14,
        shimmer_depth: 0.07,
        shimmer_hz: 4.1,
        stereo_width: 0.30,
        gain: 0.92,
        ..TENOR_SAX
    },
    wg_mix_soft: 0.42,
    wg_mix_full: 0.58,
    lock: 0.0,
    transient_wg_boost: 0.34,
    transient_ms: 56.0,
    subtone_air: 0.095,
    subtone_hz: 1120.0,
    subtone_q: 0.90,
    subtone_track: 0.38,
    bark_threshold: 0.52,
    bark_drive: 3.0,
    bark_asym: 0.26,
    bark_mix: 0.52,
    bark_tone_hz: 1850.0,
    growl_bite: 0.44,
    growl_hz: 58.0,
    room: 0.24,
    gain: 0.60,
};

/// Nordic Fjord Trumpet-Flute (`dw-nordic-horn`): a
/// breathy bamboo shakuhachi jet waveguide fused with a velvet muted spectral horn that blooms
/// without effort from pure misty air into a golden brass bell cry.
pub static DW_NORDIC_HORN: HybridProfile = HybridProfile {
    id: "dw-nordic-horn",
    name: "dw-nordic-horn · Fjord Whisper Horn",
    wg: WgProfile {
        id: "dw-nordic-horn",
        name: "dw-nordic-horn · Fjord Whisper Horn",
        bend_range: 2.5,
        breath_pitch_cents: 4.0,
        gain: 0.022,
        ..DW_WG_SHAKUHACHI
    },
    sp: Profile {
        id: "dw-nordic-horn",
        name: "dw-nordic-horn · Fjord Whisper Horn",
        ref_note: 65.0,
        slope: 0.88,
        register_break: 0,
        formants: [
            Formant { hz: 520.0, db: 10.8, octaves: 0.68 },
            Formant { hz: 1280.0, db: 11.5, octaves: 0.58 },
            Formant { hz: 2450.0, db: 4.2, octaves: 0.50 },
        ],
        cutoff_hz: 1950.0,
        cutoff_track: 0.35,
        rolloff_db_oct: 13.0,
        highpass_hz: 140.0,
        breath_curve: 0.68,
        loudness_exp: 1.32,
        soft_brightness: 0.06,
        kappa: 1.35,
        brass_threshold: 0.56,
        brass_amount: 0.72,
        bite_brightness: 0.32,
        vibrato_level_db: 5.5,
        vibrato_bright: 0.14,
        blip: 0.24,
        noise_level: 0.058,
        noise_breath_exp: 1.15,
        noise_pitch_exp: 0.22,
        noise_hz: 2900.0,
        noise_q: 0.75,
        noise_harmonic: 0.52,
        attack_ms: 24.0,
        scoop_cents: 22.0,
        scoop_ms: 42.0,
        chiff: 0.85,
        slur_ms: 22.0,
        release_ms: 95.0,
        breath_pitch_cents: 2.5,
        bend_range: 2.5,
        formant_breath_oct: 0.26,
        sub_level: 0.10,
        shimmer_depth: 0.09,
        shimmer_hz: 4.3,
        stereo_width: 0.44,
        leap_glide_ms: 32.0,
        gain: 1.02,
        ..TRUMPET
    },
    wg_mix_soft: 0.52,
    wg_mix_full: 0.32,
    lock: 0.0,
    transient_wg_boost: 0.30,
    transient_ms: 65.0,
    subtone_air: 0.13,
    subtone_hz: 2200.0,
    subtone_q: 0.80,
    subtone_track: 0.45,
    bark_threshold: 0.68,
    bark_drive: 1.8,
    bark_asym: 0.15,
    bark_mix: 0.28,
    bark_tone_hz: 1850.0,
    growl_bite: 0.18,
    growl_hz: 66.0,
    room: 0.36,
    gain: 0.94,
};

/// Virtuoso Breath-Bowed Solo Violin / Viola (`dw-gypsy-violin`): Real Helmholtz stick-slip
/// string waveguide attacks and bow-rosin bite seamlessly driving a rich Guarneri-voiced spectral
/// violin body with singing fingerboard portamento and intense vibrato coupling.
pub static DW_GYPSY_VIOLIN: HybridProfile = HybridProfile {
    id: "dw-gypsy-violin",
    name: "dw-gypsy-violin · Solo Violin",
    wg: WgProfile {
        id: "dw-gypsy-violin",
        name: "dw-gypsy-violin · Solo Violin",
        low_note: 55,
        high_note: 93,
        ref_note: 69.0,
        loss_hz: 7600.0,
        radiation_hz: 320.0,
        tilt_hz_soft: 1450.0,
        tilt_hz_full: 16000.0,
        tune: [0.0; TUNE_POINTS],
        body: [
            Formant { hz: 285.0, db: 9.8, octaves: 0.48 },
            Formant { hz: 540.0, db: 8.2, octaves: 0.55 },
            Formant { hz: 2650.0, db: 9.4, octaves: 0.52 },
        ],
        gain: 0.18,
        ..DW_WG_BOWED_VIOLA
    },
    sp: Profile {
        id: "dw-gypsy-violin",
        name: "dw-gypsy-violin · Solo Violin",
        ref_note: 69.0,
        slope: 0.78,
        even_db: 0.0,
        even_db_upper: 0.0,
        register_break: 0,
        formants: [
            Formant { hz: 285.0, db: 10.2, octaves: 0.48 },
            Formant { hz: 980.0, db: 7.4, octaves: 0.58 },
            Formant { hz: 2720.0, db: 10.6, octaves: 0.46 },
        ],
        cutoff_hz: 5600.0,
        cutoff_track: 0.38,
        rolloff_db_oct: 10.5,
        highpass_hz: 185.0,
        breath_curve: 0.72,
        loudness_exp: 1.26,
        soft_brightness: 0.14,
        kappa: 1.18,
        brass_threshold: 0.70,
        brass_amount: 0.42,
        bite_brightness: 0.34,
        vibrato_level_db: 5.8,
        vibrato_bright: 0.20,
        blip: 0.22,
        noise_level: 0.030,
        noise_breath_exp: 1.30,
        noise_pitch_exp: 0.20,
        noise_hz: 3800.0,
        noise_q: 0.85,
        noise_track: 0.35,
        noise_harmonic: 0.42,
        attack_ms: 16.5,
        attack_pitch_exp: 0.45,
        attack_drive_exp: 1.35,
        accent_db: 2.4,
        accent_ms: 46.0,
        tongue_speed: 1.5,
        accent_soft: 0.32,
        tongue_breath_exp: 2.5,
        tongue_noise: 0.08,
        tongue_ms: 14.0,
        scoop_cents: 18.0,
        scoop_ms: 32.0,
        chiff: 0.0,
        slur_ms: 15.0,
        slur_dip: 0.08,
        leap_dip: 0.10,
        octave_dip: 0.06,
        octave_seed: 0.86,
        slur_noise: 0.03,
        release_ms: 72.0,
        breath_pitch_cents: 0.0,
        bend_range: 2.5,
        jitter_cents: 3.8,
        jitter_db: 0.7,
        room: 0.0,
        gain: 0.98,
        formant_breath_oct: 0.08,
        sub_level: 0.0,
        shimmer_depth: 0.16,
        shimmer_hz: 5.6,
        stereo_width: 0.44,
        bell_chiff: 0.48,
        bell_decay_ms: 30.0,
        leap_glide_ms: 28.0,
    },
    wg_mix_soft: 0.40,
    wg_mix_full: 0.50,
    lock: 0.0,
    transient_wg_boost: 0.38,
    transient_ms: 48.0,
    subtone_air: 0.045,
    subtone_hz: 3600.0,
    subtone_q: 1.15,
    subtone_track: 0.35,
    bark_threshold: 0.66,
    bark_drive: 1.9,
    bark_asym: 0.14,
    bark_mix: 0.26,
    bark_tone_hz: 3100.0,
    growl_bite: 0.16,
    growl_hz: 78.0,
    room: 0.30,
    gain: 0.95,
};

/// Impossible Acoustic-Crystal Reed (`dw-amber-duduk`): Symmetrical double-reed conical
/// waveguide physically articulating an apricot-wood duduk + spun-amber harmonic resonator that
/// blooms into a shimmering human choir-reed at `ff`.
pub static DW_AMBER_DUDUK: HybridProfile = HybridProfile {
    id: "dw-amber-duduk",
    name: "dw-amber-duduk · Silk & Amber Reed",
    wg: WgProfile {
        id: "dw-amber-duduk",
        name: "dw-amber-duduk · Silk & Amber Reed",
        low_note: 50,
        high_note: 84,
        ref_note: 62.0,
        register_break: 67,
        loss_hz: 3900.0,
        apex_hz: 680.0,
        apex_damp_hz: 980.0,
        reed_hz: 7200.0,
        reed_hz_soft: 2400.0,
        reed_q_soft: 2.4,
        bend_range: 2.5,
        radiation_hz: 1550.0,
        tilt_hz_soft: 950.0,
        tilt_hz_full: 9800.0,
        tune: [-4.1, -4.1, -4.1, -4.1, -4.1, -5.4, -7.9, -3.7, -1.6, 5.9, 21.5, 21.5, 21.5, 21.5],
        gain: 1.15,
        ..WG_OBOE
    },
    sp: Profile {
        id: "dw-amber-duduk",
        name: "dw-amber-duduk · Silk & Amber Reed",
        ref_note: 62.0,
        slope: 0.78,
        even_db: -4.0,
        even_db_upper: 0.0,
        register_break: 68,
        formants: [
            Formant { hz: 540.0, db: 14.5, octaves: 0.38 },
            Formant { hz: 1280.0, db: 10.2, octaves: 0.42 },
            Formant { hz: 2860.0, db: 8.4, octaves: 0.36 },
        ],
        cutoff_hz: 2800.0,
        cutoff_track: 0.28,
        rolloff_db_oct: 13.5,
        breath_curve: 0.70,
        loudness_exp: 1.30,
        soft_brightness: 0.08,
        kappa: 1.28,
        brass_threshold: 0.70,
        brass_amount: 0.40,
        bite_brightness: 0.34,
        vibrato_level_db: -5.4,
        vibrato_bright: 0.14,
        attack_ms: 17.5,
        scoop_cents: 26.0,
        scoop_ms: 44.0,
        slur_ms: 20.0,
        release_ms: 85.0,
        bend_range: 2.5,
        formant_breath_oct: 0.38,
        sub_level: 0.12,
        shimmer_depth: 0.14,
        shimmer_hz: 4.1,
        stereo_width: 0.46,
        bell_chiff: 0.36,
        bell_decay_ms: 48.0,
        leap_glide_ms: 34.0,
        gain: 0.96,
        ..OBOE
    },
    wg_mix_soft: 0.36,
    wg_mix_full: 0.46,
    lock: 0.0,
    transient_wg_boost: 0.34,
    transient_ms: 52.0,
    subtone_air: 0.065,
    subtone_hz: 1850.0,
    subtone_q: 0.95,
    subtone_track: 0.35,
    bark_threshold: 0.72,
    bark_drive: 1.8,
    bark_asym: 0.16,
    bark_mix: 0.24,
    bark_tone_hz: 2150.0,
    growl_bite: 0.20,
    growl_hz: 68.0,
    room: 0.32,
    gain: 0.94,
};

// Also allow A/B'ing any of the 7 fitted orchestral winds through the Hybrid engine!
pub static HYB_TENOR_SAX: HybridProfile = HybridProfile {
    id: "tenor-sax",
    name: "Tenor sax (hybrid)",
    wg: WG_TENOR_SAX,
    sp: TENOR_SAX,
    wg_mix_soft: 0.38,
    wg_mix_full: 0.52,
    lock: 0.0,
    transient_wg_boost: 0.35,
    transient_ms: 48.0,
    subtone_air: 0.07,
    subtone_hz: 1650.0,
    subtone_q: 0.9,
    subtone_track: 0.35,
    bark_threshold: 0.68,
    bark_drive: 2.0,
    bark_asym: 0.18,
    bark_mix: 0.30,
    bark_tone_hz: 2300.0,
    growl_bite: 0.25,
    growl_hz: 70.0,
    room: 0.22,
    gain: 0.94,
};

pub static HYB_ALTO_SAX: HybridProfile = HybridProfile {
    id: "alto-sax",
    name: "Alto sax (hybrid)",
    wg: WG_ALTO_SAX,
    sp: ALTO_SAX,
    subtone_hz: 2100.0,
    bark_tone_hz: 2800.0,
    ..HYB_TENOR_SAX
};

pub static HYB_CLARINET: HybridProfile = HybridProfile {
    id: "clarinet",
    name: "Clarinet (hybrid)",
    wg: WG_CLARINET,
    sp: CLARINET,
    subtone_air: 0.04,
    subtone_hz: 1900.0,
    bark_mix: 0.12,
    growl_bite: 0.12,
    ..HYB_TENOR_SAX
};

pub static HYB_FLUTE: HybridProfile = HybridProfile {
    id: "flute",
    name: "Flute (hybrid)",
    wg: super::waveguide::WG_FLUTE,
    sp: FLUTE,
    wg_mix_soft: 0.45,
    wg_mix_full: 0.45,
    subtone_air: 0.06,
    subtone_hz: 3400.0,
    bark_mix: 0.0,
    growl_bite: 0.15,
    room: 0.25,
    ..HYB_TENOR_SAX
};

/// The part of a waveguide's level table that raises its low notes.
const fn low_trim(p: &WgProfile) -> [f32; TUNE_POINTS] {
    let mut trim = p.trim;
    let mut i = 0;
    while i < TUNE_POINTS {
        trim[i] = trim[i].max(0.0);
        i += 1;
    }
    trim
}

pub static HYB_TRUMPET: HybridProfile = HybridProfile {
    id: "trumpet",
    name: "Trumpet (hybrid)",
    // The blend is voiced for a waveguide that is loud from soft breath on. As loud as the spectral
    // half at every breath, the two beat against each other. Only the low notes are raised.
    wg: WgProfile { breath_curve: 1.0, dynamics_db: 0.89, gain: 0.346, trim: low_trim(&WG_TRUMPET), ..WG_TRUMPET },
    sp: TRUMPET,
    subtone_air: 0.02,
    bark_threshold: 0.62,
    bark_drive: 2.2,
    bark_mix: 0.25,
    bark_tone_hz: 1950.0,
    growl_bite: 0.22,
    ..HYB_TENOR_SAX
};

pub static HYB_FRENCH_HORN: HybridProfile = HybridProfile {
    id: "french-horn",
    name: "French horn (hybrid)",
    wg: WgProfile {
        breath_curve: 1.0,
        dynamics_db: 12.0,
        gain: 0.25,
        trim: low_trim(&WG_FRENCH_HORN),
        ..WG_FRENCH_HORN
    },
    sp: FRENCH_HORN,
    bark_tone_hz: 1100.0,
    ..HYB_TRUMPET
};

pub static HYB_OBOE: HybridProfile = HybridProfile {
    id: "oboe",
    name: "Oboe (hybrid)",
    wg: WG_OBOE,
    sp: OBOE,
    subtone_air: 0.02,
    bark_mix: 0.15,
    growl_bite: 0.12,
    ..HYB_TENOR_SAX
};

pub static HYB_BASSOON: HybridProfile = HybridProfile {
    id: "bassoon",
    name: "Bassoon (hybrid)",
    wg: WG_BASSOON,
    sp: BASSOON,
    subtone_air: 0.03,
    bark_mix: 0.18,
    bark_tone_hz: 1150.0,
    growl_bite: 0.15,
    ..HYB_TENOR_SAX
};

/// Signature `dw-*` hybrid instruments first, followed by hybrid versions of the 8 acoustic winds
/// so `e` / `Tab` A/Bs seamlessly across Spectral, Waveguide, and Hybrid!
pub static DW_HYBRID_PROFILES: [&HybridProfile; 6] =
    [&DW_MIDNIGHT_SAX, &DW_ALTO_CRY, &DW_BARI_GROWL, &DW_NORDIC_HORN, &DW_GYPSY_VIOLIN, &DW_AMBER_DUDUK];

pub static ACOUSTIC_HYBRID_PROFILES: [&HybridProfile; 8] =
    [&HYB_TENOR_SAX, &HYB_ALTO_SAX, &HYB_CLARINET, &HYB_FLUTE, &HYB_TRUMPET, &HYB_FRENCH_HORN, &HYB_OBOE, &HYB_BASSOON];

pub fn all_hybrid_profiles() -> impl Iterator<Item = &'static HybridProfile> {
    DW_HYBRID_PROFILES.iter().chain(ACOUSTIC_HYBRID_PROFILES.iter()).copied()
}

pub fn hybrid_profile_by_id(id: &str) -> Option<&'static HybridProfile> {
    all_hybrid_profiles()
        .find(|p| p.id == id)
        .or_else(|| ACOUSTIC_HYBRID_PROFILES.iter().copied().find(|p| id.strip_suffix("-classic") == Some(p.id)))
}
