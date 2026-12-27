//! Waveguide wind instruments: a nonlinear exciter coupled to a delay-line bore.
//!
//! Where the spectral engine describes the sound (partials as functions of breath), these
//! models simulate the feedback loop and let the sound emerge: Worman brightening,
//! attack build-up, slur transients, regime changes, and bore-coloured breath noise.
//!
//! - Reed (clarinet, sax): the quasistatic reed of Dalmont et al. with a 2nd-order reed
//!   resonator, solved explicitly as in Guillemain, Kergomard & Voinier (2005), so there is
//!   no iteration and no instability at the junction. The clarinet bore is a cylinder; the
//!   saxophone cone is the main bore in parallel with a short branch for the missing apex,
//!   whose combined resonances are exactly harmonic.
//! - Jet (flute): open–open bore; the acoustic velocity deflects a jet after its transit
//!   time, a tanh edge splits it, and the flow's derivative drives the pipe (jet-drive model).
//! - Lips (brass): the same valve equations, blown open instead of closed, with a sharper
//!   resonance tuned near the played partial of a valve-selected bore. Real trumpet
//!   valve/partial selection, so lip slurs and valve changes behave differently.
//!
//! Shared with the spectral engine: performance state, articulation, breath smoothing, room.
//! Real-time safe: allocation only in `new`.

mod modes;
pub mod parts;
mod profile;

pub use modes::{Mode, Registers};
pub use profile::{
    all_wg_profiles, wg_profile_by_id, Exciter, WgProfile, DW_WG_BASS_CLARINET, DW_WG_BOWED_VIOLA, DW_WG_ENGLISH_HORN,
    DW_WG_MUTED_BRASS, DW_WG_PANPIPE, DW_WG_PROFILES, DW_WG_SHAKUHACHI, DW_WG_SLIDE_FLUGEL, DW_WG_SOPRANO_SAX,
    TUNED_BREATH, TUNE_LOW, TUNE_POINTS, TUNE_STEP, WG_ALTO_SAX, WG_BASSOON, WG_CLARINET, WG_FLUTE, WG_FRENCH_HORN,
    WG_OBOE, WG_PROFILES, WG_TENOR_SAX, WG_TRUMPET,
};

use super::articulation::Articulation;
use super::room::Room;
use crate::perform::Control;
use crate::synth::{flush, midi_hz, BreathSmoother, FilterMode, Performance, Svf, SvfCoeffs};
use parts::{noise_gain, Biquad, DcBlock, Delay, HalfBand, Noise, OnePole};
use profile::SECOND_Q;

const BLOCK: usize = 16;
/// Lowest bore frequency the delay lines are sized for.
const MIN_HZ: f32 = 12.0;
/// Leaps re-tune the bore this fast; the regime change itself is left to the physics.
/// Key travel time of a leap (recordings: the pitch switches within 0–2.5 ms).
const KEY_LEAP_S: f32 = 0.004;
/// Shortest disturbance of a slur on brass, in round trips of the tube.
const BRASS_DIP_TRIPS: f32 = 1.0;
/// Share of the tongue release time a hard tongue saves.
const TONGUE_HARD_SHARE: f32 = 0.6;
const STEP_SEMITONES: f32 = 2.5;
const VIBRATO_SPLIT_HZ: f32 = 1.5;
/// Soft attacks voice at most this many times slower than full-breath ones.
const VOICING_MAX_FACTOR: f32 = 4.0;
/// Where the attack's voicing starts the loss corner, relative to the played frequency.
const VOICING_START_HARMONIC: f32 = 1.4;
/// The register hole: how long it is with what the air outside adds, and how fast its key opens.
const VENT_M: f32 = 0.013;
const VENT_KEY_S: f32 = 0.004;
/// Notes above `register_break` that the hole serves (a clarinet's written B4 to C6).
const VENT_RANGE: f32 = 13.0;
const SOUND_M_S: f32 = 343.0;
/// Loss of the air jet through the register hole, for pressures relative to the reed's closing one
/// (Szwarcberg et al. 2025). A hole without it leaves the note in its first register.
const VENT_JET: f32 = 0.2;
/// Round-trip loss of the three times longer tube, as a power of the short one's: three times the
/// walls, but still one bell.
const VENT_LOSS: f32 = 2.0;
/// `WgProfile::steepen` counts samples at this rate, so a sound is as brassy at any other.
const STEEPEN_RATE: f32 = 48_000.0;
/// The partial that is steepened half as much as the lowest.
const STEEPEN_PARTIAL: f32 = 8.0;
/// The buzz of the lips is strongest this long after the tongue leaves, or after this many round
/// trips of a long tube, and is over after `BUZZ_LASTS` times that.
const BUZZ_PEAK_S: f32 = 0.022;
const BUZZ_PEAK_TRIPS: f32 = 2.0;
const BUZZ_LASTS: f32 = 4.0;
/// The open-loop pilot acts during the attack only, at this share of the guard's strength.
const PILOT_MAX_S: f32 = 0.1;
const PILOT_OPEN_SHARE: f32 = 0.3;
/// The regime guard listens after the attack has had time to settle on a regime; on the
/// fundamental the share is ≥ 0.4, cracked ~0.
const GUARD_DELAY_S: f32 = 0.02;
const GUARD_SHARE: f32 = 0.15;
const GUARD_ATTACK_S: f32 = 0.005;
const GUARD_RELEASE_S: f32 = 0.02;
/// This long after an attack or a slur the guard also listens for notes that fade: healthy ones have more
/// power at the fundamental than this share of the blowing pressure's.
const HOLD_AFTER_S: f32 = 0.1;
const HOLD_BELOW: f32 = 0.0025;
/// The push that holds them, as a share of the guard's strength, and how fast it comes. This much
/// makes them about as loud as their neighbours that sound by themselves. It must not follow the
/// note's level: a push that comes and goes makes these notes jump.
const HOLD_SHARE: f32 = 0.05;
const HOLD_S: f32 = 0.02;
/// Integration time of the regime guard's ear.
const EAR_S: f32 = 0.01;
/// The loss corner stays at least this many times above the played frequency.
const LOSS_MIN_HARMONIC: f32 = 2.0;
/// Where the pressure at which a note starts to sound is looked for, and in how many halvings.
const SPEAK_RANGE: (f32, f32) = (0.2, 0.9);
const SPEAK_STEPS: usize = 12;
/// No embouchure is opened further than this to let a note speak.
const SPEAK_MAX_OPENING: f32 = 1.2;
/// How much slower the pressure grows with breath from its raised soft end, until it meets the
/// profile's own line.
const SPEAK_SLOPE: f32 = 0.25;
/// Reflection at the open end of the missing-apex branch.
const APEX_LOSS: f32 = 0.98;
/// Jet: corner of its hydrodynamic low-pass relative to f0.
const JET_LP_HARMONIC: f32 = 3.0;
/// Time constant of the level following `trim`.
const TRIM_S: f32 = 0.008;
const LIMIT: f32 = 0.9;
const LIMIT_RELEASE_S: f32 = 0.08;
const SILENT: f32 = 1e-5;
const DRIFT: [(f32, f32); 3] = [(0.4, 0.6), (2.5, 0.3), (11.0, 0.1)];

/// Per-sample loop parameters, ramped linearly across a control block.
#[derive(Debug, Clone, Copy, Default)]
struct Ctrl {
    delay: f32,
    aux: f32,
    pressure: f32,
    opening: f32,
    zeta: f32,
    turbulence: f32,
    air: f32,
    loss: f32,
    pilot: f32,
    /// Gain of the even harmonics, and half a period of the note, in samples.
    even: f32,
    half: f32,
    /// How far the register hole is open, and the way to it from the reed, in samples.
    vent: f32,
    vent_at: f32,
}

impl Ctrl {
    fn lerp(&self, to: &Ctrl, t: f32) -> Ctrl {
        let l = |a: f32, b: f32| a + (b - a) * t;
        Ctrl {
            delay: l(self.delay, to.delay),
            aux: l(self.aux, to.aux),
            pressure: l(self.pressure, to.pressure),
            opening: l(self.opening, to.opening),
            zeta: l(self.zeta, to.zeta),
            turbulence: l(self.turbulence, to.turbulence),
            air: l(self.air, to.air),
            loss: l(self.loss, to.loss),
            pilot: l(self.pilot, to.pilot),
            even: l(self.even, to.even),
            half: l(self.half, to.half),
            vent: l(self.vent, to.vent),
            vent_at: l(self.vent_at, to.vent_at),
        }
    }
}

#[derive(Debug, Clone)]
pub struct WaveguideInstrument {
    /// The device's rate, and the rate of the loop: `over` (1 or 2) times that.
    rate: f32,
    sr: f32,
    over: usize,
    half_band: HalfBand,
    /// Keeps the noises as loud at any rate as they are at 48 kHz.
    noise_gain: f32,
    profile: WgProfile,
    pub perf: Performance,
    breath: BreathSmoother,
    noise: Noise,

    /// Fingered pitch after slur and glide transitions.
    note_pitch: f32,
    /// Brass: bore pitch (valve combination), and the partial the lips play on it.
    bore_note: f32,
    partial: f32,
    bend_slow: f32,
    pitch_drift: [f32; 3],
    drift_lp: [[f32; 2]; 2],
    level_drift: [f32; 3],
    /// Block-rate pressure and tongue opening (before the per-sample ramp).
    press: f32,
    open: f32,
    /// Progress of the attack voicing, 0 → 1.
    voicing: f32,
    /// Drive the reed resonator was last set for.
    reed_drive: f32,
    pilot_phase: f32,
    pilot_dt: f32,
    /// Key transition: main delay and pitch of the old fingering, blend 0 (old) → 1 (new), per sample.
    key_from: f32,
    key_pitch: f32,
    key_mix: f32,
    key_step: f32,
    key_loss: f32,
    /// Disturbance of the last key change: progress 0 → 1, per sample.
    dip_t: f32,
    dip_step: f32,
    /// Lip tuning during a slur, gliding from the old note, and the time since it began.
    lip_from: f32,
    since_slur: f32,
    /// Force of the player's own buzz on the lips now, relative to the blowing pressure.
    buzz: f32,
    /// Heterodyne of the mouthpiece pressure at the pilot frequency, its power, and its mean: how much
    /// of the oscillation is the intended fundamental (the regime guard's ear).
    ear: [f32; 4],
    ear_a: f32,
    /// Regime guard drive, 0..1.
    guard: f32,
    /// The lasting push for a note that cannot sound by itself.
    hold: f32,
    cur: Ctrl,
    /// Output level from `dynamics_db`: block target and the value reached.
    level: f32,
    level_now: f32,
    /// `trim` for the pitch played, in dB, gliding so that a leap does not click.
    trim: f32,
    /// Gain of the even harmonics, following the register, and the sound of the last half period.
    even: f32,
    echo: Delay,
    second: Svf,

    /// The bore; with a register hole, the part below it.
    bore: Delay,
    /// Register hole: the way down to it and back up, the hole itself, its key, and how far it is.
    above: [Delay; 2],
    hole: Delay,
    vent_open: f32,
    vent_at: f32,
    /// Missing-apex branch (sax, brass) or jet delay (flute).
    aux: Delay,
    /// Two one-poles: a tone-hole lattice or bell cutoff is steeper than 6 dB/oct.
    loss_lp: [OnePole; 2],
    loop_dc: DcBlock,
    apex_lp: OnePole,
    /// Mouthpiece: cup pressure and throat flow.
    cup_p: f32,
    cup_u: f32,
    /// Valve (reed or lip) displacement now and one sample ago; −1 = closed.
    valve_x: [f32; 2],
    /// Valve resonator update: [2A − 1, A − B, 1 / (A + B)].
    valve_k: [f32; 3],
    jet_lp: OnePole,
    last_out: f32,
    turb_lp: OnePole,
    air_bp: Svf,
    air_coeffs: SvfCoeffs,
    rad_lp: OnePole,
    tilt: [OnePole; 2],
    tilt_drive: f32,
    out_dc: DcBlock,
    body: [Biquad; 3],
    room: Room,
    limit_env: f32,
    limit_release: f32,
}

impl WaveguideInstrument {
    pub fn new(sample_rate: f32, profile: &WgProfile) -> Self {
        let sr = sample_rate.max(1.0);
        // Room for twice the rate, so that changing the sound allocates nothing.
        let len = (2.0 * sr / MIN_HZ) as usize + 8;
        let mut inst = Self {
            rate: sr,
            sr,
            over: 1,
            half_band: HalfBand::default(),
            noise_gain: noise_gain(sr),
            profile: *profile,
            perf: Performance::default(),
            breath: BreathSmoother::default(),
            noise: Noise::default(),
            note_pitch: 60.0,
            bore_note: 60.0,
            partial: 1.0,
            bend_slow: 0.0,
            pitch_drift: [0.0; 3],
            drift_lp: [[0.0; 2]; 2],
            level_drift: [0.0; 3],
            press: 0.0,
            open: 0.0,
            voicing: 1.0,
            reed_drive: -1.0,
            pilot_phase: 0.0,
            pilot_dt: 0.0,
            key_from: 0.0,
            key_pitch: 60.0,
            key_mix: 1.0,
            key_step: 0.0,
            key_loss: 0.0,
            dip_t: 1.0,
            dip_step: 0.0,
            lip_from: 60.0,
            since_slur: f32::INFINITY,
            buzz: 0.0,
            ear: [0.0; 4],
            ear_a: 1.0 - (-1.0 / (EAR_S * sr)).exp(),
            guard: 0.0,
            hold: 0.0,
            cur: Ctrl::default(),
            level: 1.0,
            level_now: 1.0,
            trim: 0.0,
            even: 1.0,
            echo: Delay::new(len / 2),
            second: Svf::default(),
            bore: Delay::new(len),
            above: [Delay::new(len / 4), Delay::new(len / 4)],
            hole: Delay::new((4.0 * VENT_M / SOUND_M_S * sr) as usize + 8),
            vent_open: 0.0,
            vent_at: 0.0,
            aux: Delay::new(len),
            loss_lp: [OnePole::default(); 2],
            loop_dc: DcBlock::new(sr, 20.0),
            apex_lp: OnePole::default(),
            cup_p: 0.0,
            cup_u: 0.0,
            valve_x: [0.0; 2],
            valve_k: [0.0; 3],
            jet_lp: OnePole::default(),
            last_out: 0.0,
            turb_lp: OnePole::default(),
            air_bp: Svf::default(),
            air_coeffs: SvfCoeffs::new(1000.0, 0.7, sr, FilterMode::BandPass),
            rad_lp: OnePole::default(),
            tilt: [OnePole::default(); 2],
            tilt_drive: -1.0,
            out_dc: DcBlock::new(sr, 20.0),
            body: [Biquad::default(); 3],
            room: Room::new(sr),
            limit_env: LIMIT,
            limit_release: (-1.0 / (LIMIT_RELEASE_S * sr)).exp(),
        };
        inst.set_profile(profile);
        inst
    }

    pub fn profile(&self) -> &WgProfile {
        &self.profile
    }

    /// Swap the instrument; filters are re-derived, sound state is kept (call `reset` to silence).
    pub fn set_profile(&mut self, profile: &WgProfile) {
        let p = *profile;
        let over = (p.loop_rate(self.rate) / self.rate).round() as usize;
        if over != self.over {
            // Nothing that sounds now has a meaning at the other rate.
            self.over = over;
            self.sr = self.rate * over as f32;
            self.noise_gain = noise_gain(self.sr);
            self.ear_a = 1.0 - (-1.0 / (EAR_S * self.sr)).exp();
            self.loop_dc = DcBlock::new(self.sr, 20.0);
            self.out_dc = DcBlock::new(self.sr, 20.0);
            self.clear();
        }
        let sr = self.sr;
        self.profile = p;
        for lp in &mut self.loss_lp {
            lp.set_hz(p.loss_hz, sr);
        }
        self.turb_lp.set_hz(3000.0, sr);
        self.apex_lp.set_hz(p.apex_damp_hz.max(1.0), sr);
        self.rad_lp.set_hz(p.radiation_hz.max(1.0), sr);
        self.air_coeffs = SvfCoeffs::new(p.air_hz, 0.7, sr, FilterMode::BandPass);
        self.set_valve(p.reed_hz);
        self.reed_drive = -1.0;
        for (bq, f) in self.body.iter_mut().zip(p.body.iter()) {
            bq.set_peak(f.hz, f.db, f.octaves, sr);
        }
    }

    /// Valve resonator at `hz` with damping `reed_q` (centred differences, explicit in time).
    fn set_valve(&mut self, hz: f32) {
        self.set_valve_q(hz, self.profile.reed_q);
    }

    fn set_valve_q(&mut self, hz: f32, q: f32) {
        let wr = std::f32::consts::TAU * hz.clamp(20.0, 0.4 * self.sr);
        let a = (self.sr / wr).powi(2);
        let b = q * self.sr / (2.0 * wr);
        self.valve_k = [2.0 * a - 1.0, a - b, 1.0 / (a + b)];
    }

    /// Round-trip gain left during a key change (1 otherwise).
    #[inline]
    fn key_leak(&self) -> f32 {
        1.0 - self.key_loss * 4.0 * self.dip_t * (1.0 - self.dip_t)
    }

    /// The wave returning from the bore; during a key change, from both the old and the new end.
    #[inline]
    fn bore_tap(&self, delay: f32) -> f32 {
        self.bore_tap_below(delay, 0.0)
    }

    /// The same for a wave that enters `above` samples of the round trip further down.
    #[inline]
    fn bore_tap_below(&self, delay: f32, above: f32) -> f32 {
        let leak = self.key_leak();
        if self.key_mix >= 1.0 {
            return leak * self.bore.tap(delay - above);
        }
        let m = self.key_mix;
        leak * ((1.0 - m) * self.bore.tap(self.key_from - above) + m * self.bore.tap(delay - above))
    }

    /// The bore with its register hole: what comes back to the reed, and what goes on to the bell.
    /// The hole is small and long, so the pressure above, below and in it is the same (Szwarcberg et
    /// al. 2025); at its outer end the air leaves in a jet and only part of the wave turns around.
    #[inline]
    fn tick_vented(&mut self, c: &Ctrl) -> (f32, f32) {
        let down = self.above[0].tap(c.vent_at);
        let below = self.bore_tap_below(c.delay, 2.0 * c.vent_at);
        let below = -c.loss * self.loss_tick(below);
        let out = self.hole.tap(2.0 * VENT_M / SOUND_M_S * self.sr);
        let hole = out * (1.0 - 4.0 / (1.0 + (1.0 + VENT_JET * out.abs()).sqrt()));
        let y = c.vent * self.profile.vent * self.profile.vent;
        let p = 2.0 * (down + below + y * hole) / (2.0 + y);
        let back = self.above[1].tap(c.vent_at);
        self.hole.push(p - hole);
        self.bore.push(p - below);
        self.above[1].push(p - down);
        (back, p - below)
    }

    /// Blowing pressure at which the note starts to sound, where that is known.
    fn starts_at(&self, drive: f32) -> Option<f32> {
        let p = &self.profile;
        if p.apex_hz > 0.0 || !matches!(p.exciter, Exciter::Reed | Exciter::DoubleReed) {
            return None;
        }
        let hz = midi_hz(self.note_pitch);
        let mut lp = OnePole::default();
        lp.set_hz(p.loss_hz.max(LOSS_MIN_HARMONIC * hz), self.sr);
        let loss = wall_loss(p, hz / midi_hz(p.ref_note));
        let loss = if self.vent_serves() { loss.powf(VENT_LOSS) } else { loss };
        let gain = loss * lp.lowpass_magnitude(hz, self.sr).powi(2);
        let (reed_hz, reed_q) = reed_at(p, drive);
        let zeta = p.zeta * embouchure_at(p, drive);
        if reed_hz <= 0.0 || zeta <= 0.0 {
            return None;
        }
        Some(speaking_pressure(hz, gain, zeta, reed_hz, reed_q, p.exciter == Exciter::DoubleReed))
    }

    /// Embouchure (ζ) at which a note of a cone starts to sound at this pressure, where that is
    /// known. Near that point a cone wants a wider opening, not more pressure.
    fn opening_that_speaks(&self, pressure: f32, reed_hz: f32, reed_q: f32) -> Option<f32> {
        let p = &self.profile;
        let double_reed = p.exciter == Exciter::DoubleReed;
        if p.apex_hz <= 0.0 || !(double_reed || p.exciter == Exciter::Reed) || reed_hz <= 0.0 {
            return None;
        }
        let hz = midi_hz(self.note_pitch);
        let period = self.sr / hz;
        let mut lp = OnePole::default();
        lp.set_hz(p.loss_hz.max(LOSS_MIN_HARMONIC * hz), self.sr);
        let bore = wall_loss(p, hz / midi_hz(p.ref_note)) * lp.lowpass_magnitude(hz, self.sr).powi(2);
        let damped = if p.apex_damp_hz > 0.0 { self.apex_lp.lowpass_magnitude(hz, self.sr) } else { 1.0 };
        // What each branch returns, −g·e^(−jθ), as its share of the pressure: Re a/(1 + a).
        let share = |g: f32, turn: f32| {
            let (sin, cos) = (std::f32::consts::TAU * turn).sin_cos();
            let (re, im) = (-g * cos, g * sin);
            (re * (1.0 + re) + im * im) / ((1.0 + re) * (1.0 + re) + im * im).max(1e-9)
        };
        let tip = apex_delay(p, period, hz, self.sr) / period;
        let lost = 2.0 * (1.0 - share(bore, 1.0 - tip) - share(APEX_LOSS * damped, tip));
        // The reed's admittance grows in proportion to ζ.
        let gives = reed_admittance(hz, pressure, 1.0, reed_hz, reed_q, double_reed).0;
        (gives > 0.05).then(|| (lost / gives).clamp(0.0, SPEAK_MAX_OPENING))
    }

    /// Takes the pilot and the guard away, from the note that sounds now as well.
    pub fn stop_helping(&mut self) {
        self.profile.seed = 0.0;
        (self.guard, self.hold) = (0.0, 0.0);
    }

    /// Is the note one that the register hole serves?
    fn vent_serves(&self) -> bool {
        let above = self.note_pitch - f32::from(self.profile.register_break);
        self.profile.vented() && (-0.5..VENT_RANGE + 0.5).contains(&above)
    }

    fn loss_phase_delay(&self, hz: f32) -> f32 {
        self.loss_lp.iter().map(|lp| lp.phase_delay(hz, self.sr)).sum()
    }

    #[inline]
    fn loss_tick(&mut self, x: f32) -> f32 {
        let y = self.loss_lp[0].tick(x);
        self.loss_lp[1].tick(y)
    }

    /// Share of the mouthpiece pressure's oscillating power at the intended frequency (0..1):
    /// is the oscillation on its fundamental? (Diagnostic; the mean blowing pressure excluded.)
    pub fn regime_share(&self) -> f32 {
        let ac = (self.ear[2] - self.ear[3] * self.ear[3]).max(1e-12);
        (2.0 * (self.ear[0] * self.ear[0] + self.ear[1] * self.ear[1]) / ac).min(1.0)
    }

    /// Power of the mouthpiece pressure at the intended frequency.
    fn fundamental(&self) -> f32 {
        2.0 * (self.ear[0] * self.ear[0] + self.ear[1] * self.ear[1])
    }

    /// What the regime guard listens for: the fundamental's power relative to the oscillation
    /// *or* the blowing pressure, whichever is larger. Low means cracked (octave, twelfth) or
    /// not (yet) oscillating strongly. On the trumpet's low notes the lips alone do not sustain
    /// a strong fundamental, and the guard keeps supplying it: a stand-in (see the theory doc).
    fn guard_share(&self) -> f32 {
        let fundamental = self.fundamental();
        let ac = (self.ear[2] - self.ear[3] * self.ear[3]).max(0.0);
        let denom = if self.profile.valve_stiffness > 0.0 {
            // Self-sustained lips (`ear` tracks `valve_x` in `[-0.03, ~0.8]`): compare against
            // the oscillating `valve_x` power only, with a tiny constant floor while silent.
            ac.max(1e-4)
        } else {
            ac.max(self.ear[3] * self.ear[3]).max(1e-12)
        };
        fundamental / denom
    }

    pub fn articulation(&self) -> Articulation {
        self.perf.part.articulation().for_break(self.profile.register_break)
    }

    /// Silence everything, including the room; keep breath calibration and profile.
    pub fn reset(&mut self) {
        self.perf.reset();
        self.clear();
    }

    /// Silences the sound itself, leaving the part it plays alone.
    pub fn clear(&mut self) {
        self.breath.reset();
        self.note_pitch = 60.0;
        self.key_pitch = 60.0;
        self.bore_note = 60.0;
        self.partial = 1.0;
        self.bend_slow = 0.0;
        self.pitch_drift = [0.0; 3];
        self.drift_lp = [[0.0; 2]; 2];
        self.level_drift = [0.0; 3];
        self.press = 0.0;
        self.open = 0.0;
        self.voicing = 1.0;
        self.key_mix = 1.0;
        self.dip_t = 1.0;
        self.since_slur = f32::INFINITY;
        self.ear = [0.0; 4];
        self.guard = 0.0;
        self.hold = 0.0;
        self.cur = Ctrl::default();
        self.bore.clear();
        self.above.iter_mut().for_each(Delay::clear);
        self.hole.clear();
        self.vent_open = 0.0;
        self.vent_at = 0.0;
        self.aux.clear();
        self.echo.clear();
        self.second.reset();
        for lp in &mut self.loss_lp {
            lp.reset();
        }
        self.loop_dc.reset();
        self.apex_lp.reset();
        self.valve_x = [0.0; 2];
        self.cup_p = 0.0;
        self.cup_u = 0.0;
        self.jet_lp.reset();
        self.last_out = 0.0;
        self.turb_lp.reset();
        self.air_bp.reset();
        self.rad_lp.reset();
        for lp in &mut self.tilt {
            lp.reset();
        }
        self.out_dc.reset();
        for b in &mut self.body {
            b.reset();
        }
        self.half_band.reset();
        self.room.reset();
        self.limit_env = LIMIT;
    }

    /// Mono: the average of the stereo room.
    pub fn render(&mut self, out: &mut [f32]) {
        for chunk in out.chunks_mut(BLOCK) {
            let mut right = [0.0f32; BLOCK];
            let right = &mut right[..chunk.len()];
            let ctl = self.perf.part.tick(chunk.len() as f32 / self.rate);
            self.render_block(&ctl, chunk, right);
            for (l, r) in chunk.iter_mut().zip(right.iter()) {
                *l = 0.5 * (*l + *r);
            }
        }
    }

    pub fn render_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.chunks_mut(BLOCK).zip(right.chunks_mut(BLOCK)) {
            let ctl = self.perf.part.tick(l.len() as f32 / self.rate);
            self.render_block(&ctl, l, r);
        }
    }

    /// One control block (at most 16 frames) of a part whose tick the caller has already run.
    pub fn render_block(&mut self, ctl: &Control, left: &mut [f32], right: &mut [f32]) {
        let n = left.len() * self.over;
        let target = self.control(ctl, n);
        let from = self.cur;
        let p = self.profile;
        let inv = 1.0 / n as f32;
        let (level_from, level_to) = (self.level_now, self.level);
        // `half` is half a period, so this is the 2nd harmonic.
        let second = if p.even_second {
            SvfCoeffs::new(self.sr / target.half.max(1.0), SECOND_Q, self.sr, FilterMode::BandPass)
        } else {
            SvfCoeffs::OFF
        };
        let uneven = p.even_low_db != 0.0 || p.even_high_db != 0.0;
        for i in 0..n {
            let t = (i + 1) as f32 * inv;
            let c = from.lerp(&target, t);
            if self.key_mix < 1.0 {
                self.key_mix = (self.key_mix + self.key_step).min(1.0);
            }
            if self.dip_t < 1.0 {
                self.dip_t = (self.dip_t + self.dip_step).min(1.0);
            }
            let level = level_from + (level_to - level_from) * t;
            let (wave, flow) = match p.exciter {
                Exciter::Reed | Exciter::DoubleReed => self.tick_valve(&c, 1.0),
                Exciter::Lips => self.tick_valve(&c, -1.0),
                Exciter::Jet => self.tick_jet(&c),
                Exciter::Bowed => self.tick_bowed(&c),
            };
            // Radiation: tone holes and bell pass the highs, reflect the lows. The sound reaches
            // the bell through the region of a moving key or valve: one way of its loss.
            let wave = if self.dip_t < 1.0 { wave * self.key_leak().max(0.0).sqrt() } else { wave };
            // Half a period later the odd harmonics have turned around and the even ones have not.
            let wave = if uneven {
                self.echo.push(wave);
                if p.even_second {
                    let even = 0.5 * (wave + self.echo.tap(c.half + 1.0));
                    wave + (c.even - 1.0) * self.second.tick(even, &second) / SECOND_Q
                } else {
                    0.5 * ((1.0 + c.even) * wave - (1.0 - c.even) * self.echo.tap(c.half + 1.0))
                }
            } else {
                wave
            };
            let radiated = wave - self.rad_lp.tick(wave);
            let air = c.air * flow * self.air_bp.tick(self.noise.white() * self.noise_gain, &self.air_coeffs);
            let mut y = self.out_dc.tick(radiated) * level;
            if p.tilt_hz_soft > 0.0 {
                let first = self.tilt[0].tick(y);
                y = self.tilt[1].tick(first);
            }
            // Breath noise follows the tone's level: recordings keep a near-constant
            // noise-to-tone ratio from pp to ff (Iowa alto sax: −38 to −36 dB).
            y += air * level;
            for b in &mut self.body {
                y = b.tick(y);
            }
            y *= p.gain;
            let y = if y.is_finite() { y } else { 0.0 };
            let (i, y) = if self.over == 2 {
                match self.half_band.push(y) {
                    Some(y) => (i / 2, y),
                    None => continue,
                }
            } else {
                (i, y)
            };
            let (l, r) = self.room.tick(y, p.room);
            self.limit_env = l.abs().max(r.abs()).max(LIMIT + (self.limit_env - LIMIT) * self.limit_release);
            let g = LIMIT / self.limit_env;
            left[i] = l * g;
            right[i] = r * g;
        }
        self.cur = target;
        self.level_now = self.level;
        if !self.cur.delay.is_finite() || !self.last_out.is_finite() {
            // A model must never stay broken: start the loop over.
            self.clear();
        }
    }

    fn control(&mut self, ctl: &Control, n: usize) -> Ctrl {
        let p = self.profile;
        let sr = self.sr;
        let block_s = n as f32 / sr;
        let triggers = ctl.triggers;
        let gate = ctl.gate;
        let raw = ctl.breath;
        let art = ctl.art.for_break(p.register_break);
        let breath = self.breath.advance(raw, n, sr) / 127.0;
        let drive = breath.powf(p.breath_curve);

        // Pitch: steps glide like a tone hole opening; leaps re-tune the bore at once and the
        // oscillation finds its new regime by itself. The glide plate is a portamento.
        let target = ctl.pitch;
        let plate_tau = ctl.glide_s;
        let gliding = plate_tau > 0.0;
        let (bore_target, partial) = match p.exciter {
            Exciter::Lips if p.continuous_slide => slide_fingering(target, p.pedal_note, p.max_partial),
            Exciter::Lips => brass_fingering(target, p.pedal_note, p.max_partial),
            _ => (target, 1.0),
        };
        if triggers.rising {
            self.trim = by_note(&p.trim, target);
            self.even = p.even_gain(target);
            self.note_pitch = target;
            self.key_pitch = target;
            self.lip_from = target;
            self.bore_note = bore_target;
        } else if gliding
            || (p.continuous_slide
                && p.exciter == Exciter::Lips
                && (partial - self.partial).abs() < 0.1
                && (target - self.note_pitch).abs() <= 5.0)
        {
            // The glide plate (or a same-partial slide step) slides the bore length continuously.
            let tau = if gliding { plate_tau } else { (p.slur_ms / 1000.0 / 9f32.ln()).max(1e-4) };
            self.note_pitch += (target - self.note_pitch) * (1.0 - (-block_s / tau).exp());
            self.bore_note += (bore_target - self.bore_note) * (1.0 - (-block_s / tau).exp());
            self.key_pitch = self.note_pitch;
            self.key_mix = 1.0;
        } else if target != self.note_pitch || bore_target != self.bore_note {
            // A key change: the bore's effective end moves at once from the old opening to the
            // new one, as fast as the key travels. The old standing wave no longer fits and
            // decays while the new one builds (the measured dip), steps blending over `slur_ms`
            // as one tone hole opens, leaps over a few ms (the recordings' near-instant switch).
            // Valve changes on brass are the same; lip slurs (same valves) change no length.
            let current = self.key_pitch + (self.note_pitch - self.key_pitch) * self.key_mix;
            let interval = (target - current).abs();
            let leap = interval > STEP_SEMITONES;
            let key_s = if leap { KEY_LEAP_S } else { p.slur_ms / 1000.0 };
            let base_loss = if (interval - 12.0).abs() < 0.5 || (interval - 24.0).abs() < 0.5 {
                p.octave_loss
            } else if leap {
                p.leap_loss
            } else {
                p.key_loss
            };
            self.key_loss = loss_per_trip(&p, base_loss, midi_hz(target));
            let mut dip_s = if leap { p.leap_ms } else { p.slur_ms } / 1000.0;
            if p.exciter == Exciter::Lips {
                // A brass tube is several wavelengths long: a disturbance shorter than its round
                // trip leaves part of the old wave whole, and the lips keep feeding it.
                dip_s = dip_s.max(BRASS_DIP_TRIPS / midi_hz(bore_target.min(self.bore_note)));
            }
            self.since_slur = 0.0;
            self.dip_t = 0.0;
            self.dip_step = 1.0 / (dip_s * sr).max(1.0);
            // Lip slurs: the lips retune over `slur_ms` and the oscillation hops partials on the way.
            self.lip_from = current;
            if bore_target != self.bore_note || p.exciter != Exciter::Lips {
                // Mid-transition, the louder of the two ends becomes the old one.
                if self.key_mix >= 0.5 {
                    self.key_from = self.cur.delay;
                    self.key_pitch = self.note_pitch;
                }
                self.key_mix = 0.0;
                self.key_step = 1.0 / (key_s * sr).max(1.0);
            } else {
                self.key_pitch = target;
            }
            self.note_pitch = target;
            self.bore_note = bore_target;
        }
        self.partial = partial;
        self.since_slur += block_s;

        let bend = ctl.bend_semitones(p.bend_range);
        self.bend_slow += (bend - self.bend_slow) * (1.0 - (-std::f32::consts::TAU * VIBRATO_SPLIT_HZ * block_s).exp());
        let vibrato = bend - self.bend_slow;
        let scoop = -p.scoop_cents / 100.0
            * (0.4 + 0.6 * art.strength)
            * (-art.since_attack / (p.scoop_ms / 1000.0).max(1e-3)).exp();
        let (pitch_drift, level_drift) = self.drift(block_s);
        // The table cancels what the valve does at the breath it was measured at. Down to the
        // breath at which the note starts to sound, that comes to nothing.
        let pressure_at = |drive: f32| p.pressure_soft + (p.pressure_full - p.pressure_soft) * drive;
        let starts = if p.speak > 0.0 { self.starts_at(drive) } else { None };
        let softest = starts.map(|s| s * (1.0 + p.speak) + SPEAK_SLOPE * (pressure_at(drive) - p.pressure_soft));
        let shaped = pressure_at(drive).max(softest.unwrap_or(0.0));
        let tuned = starts.map_or(1.0, |s| {
            let measured = pressure_at((f32::from(TUNED_BREATH) / 127.0).powf(p.breath_curve));
            ((shaped - s) / (measured - s).max(1e-3)).clamp(0.0, 1.0)
        });
        let tune = tuned * by_note(&p.tune, self.note_pitch) / 100.0;
        let breath_pitch =
            if p.breath_pitch_cents != 0.0 { p.breath_pitch_cents / 100.0 * (drive - 0.6) / 0.4 } else { 0.0 };
        let mods = bend + pitch_drift * p.jitter_cents / 100.0 + tune + breath_pitch;
        let pitch = self.note_pitch + mods + scoop;
        let f0 = midi_hz(pitch);
        let rel = f0 / midi_hz(p.ref_note);

        // Breath -> blowing pressure; a tongued attack overshoots (pressure built up behind the tongue).
        let accent =
            1.0 + p.accent * (0.5 + 0.5 * art.strength) * (-art.since_attack / (p.accent_ms / 1000.0).max(1e-3)).exp();
        let release = (-block_s / (p.release_ms / 1000.0).max(1e-3)).exp();
        if gate {
            let vib = (1.0 + p.vibrato_pressure * vibrato).max(0.0);
            self.press = shaped * accent * vib * (1.0 + level_drift * p.jitter_pressure);
            // The tongue leaves the reed over `tongue_ms`, faster when hard. A re-attack while the
            // last note still rings keeps that opening: no abrupt closure, no click.
            let tongue = (p.tongue_ms / 1000.0 * (1.0 - TONGUE_HARD_SHARE * art.strength)).max(2e-4);
            self.open += (1.0 - self.open) * (1.0 - (-block_s / tongue).exp());
        } else {
            self.press *= release;
            self.open *= release;
            if self.press < SILENT {
                self.press = 0.0;
            }
        }

        let burst =
            1.0 + p.tongue_noise * art.strength * (-art.since_attack / (p.tongue_noise_ms / 1000.0).max(1e-3)).exp();
        let turbulence = p.turbulence * burst;
        let air = p.air * (self.press / p.pressure_full.max(1e-3)).powf(1.5) * burst;
        let loss = wall_loss(&p, rel);
        let embouchure = embouchure_at(&p, drive);
        let (reed_hz_cur, reed_q_cur) = reed_at(&p, drive);
        if matches!(p.exciter, Exciter::Reed | Exciter::DoubleReed)
            && (p.reed_hz_soft > 0.0 || p.reed_q_soft > 0.0)
            && (drive - self.reed_drive).abs() > 0.002
        {
            // The lip's pressure on the reed eases off with breath (geometric interpolation).
            self.set_valve_q(reed_hz_cur, reed_q_cur);
            self.reed_drive = drive;
        }
        let needed = if p.speak > 0.0 { self.opening_that_speaks(shaped, reed_hz_cur, reed_q_cur) } else { None };
        let zeta = p.zeta * embouchure;
        let zeta = needed.map_or(zeta, |least| zeta.max((1.0 + p.speak) * least));
        let zeta = (zeta * (1.0 + p.vibrato_zeta * vibrato)).max(0.0);

        // Bore fundamental and the frequency the loop must be in tune at (brass: the played partial).
        let (bore_hz, played_hz) = match p.exciter {
            Exciter::Lips => {
                self.lip_from += (self.note_pitch - self.lip_from)
                    * (1.0 - (-block_s / (p.slur_ms / 1000.0 / 9f32.ln()).max(1e-4)).exp());
                let lip_hz = midi_hz(self.lip_from + mods + scoop) * p.lip_ratio;
                self.set_valve(lip_hz);
                let bore_hz = midi_hz(self.bore_note + mods + scoop);
                (bore_hz, bore_hz * self.partial)
            }
            _ => (f0, f0),
        };
        // The tone-hole lattice cutoff filters a note's harmonics, never its own fundamental.
        let mut loss_hz = p.loss_hz.max(LOSS_MIN_HARMONIC * played_hz);
        let mut spared = 1.0;
        if triggers.rising {
            self.voicing = 0.0;
        }
        if self.voicing < 1.0 {
            let voicing_s = p.voicing_ms / 1000.0 * drive.max(0.05).powf(-p.voicing_drive_exp).min(VOICING_MAX_FACTOR);
            self.voicing = (self.voicing + block_s / voicing_s.max(1e-4)).min(1.0);
            let start = (VOICING_START_HARMONIC * played_hz).min(loss_hz);
            let settled_hz = loss_hz;
            loss_hz = start * (loss_hz / start).powf(self.voicing * self.voicing);
            // Near the pressure at which it starts, the note cannot spare what this takes from its
            // fundamental: it would wait below that pressure. The overtones still fill in later.
            if tuned < 1.0 {
                let kept = |hz: f32| {
                    let mut lp = OnePole::default();
                    lp.set_hz(hz, sr);
                    lp.lowpass_magnitude(played_hz, sr).powi(2)
                };
                spared = (kept(settled_hz) / kept(loss_hz)).powf(1.0 - tuned * tuned);
            }
        }
        for lp in &mut self.loss_lp {
            lp.set_hz(loss_hz, sr);
        }
        let period = sr / bore_hz;
        // The register hole: the tube is three times as long, a node of the note is a third down.
        // Notes above that register have fingerings of their own and keep the short tube.
        let vented = p.vented();
        let upper = self.vent_serves();
        let trips = if upper { 3.0 } else { 1.0 };
        let loss = if upper { loss.powf(VENT_LOSS) } else { loss } * spared;
        if vented {
            let ease = |s: f32| 1.0 - (-block_s / s).exp();
            self.vent_open += (if upper { 1.0 } else { 0.0 } - self.vent_open) * ease(VENT_KEY_S / 9f32.ln());
        }
        // The mouthpiece cup acts like extra tube length (it lowers the resonances); a real
        // bell is shaped to compensate. Here the bore is shortened by the cup's reflection
        // phase at the played frequency, so the played resonance stays where the bore puts it.
        let junction_z = if p.apex_hz > 0.0 { 0.5 } else { 1.0 };
        let reed_delay = if matches!(p.exciter, Exciter::Reed | Exciter::DoubleReed) {
            reed_phase_delay(
                played_hz,
                self.press,
                zeta,
                reed_hz_cur,
                reed_q_cur,
                junction_z,
                p.exciter == Exciter::DoubleReed,
                sr,
            )
        } else {
            0.0
        };
        let loss_delay = self.loss_phase_delay(played_hz) + reed_delay - cup_phase_delay(&p, played_hz, junction_z, sr);
        if vented {
            // The reed adds to the length above the hole, as it does to the whole.
            let at = (0.25 * trips / 3.0 * period - 0.5 * reed_delay).max(2.0);
            // A new note starts there; a slur moves it as fast as the keys do.
            let slur = 1.0 - (-block_s / (p.slur_ms / 1000.0 / 9f32.ln()).max(1e-4)).exp();
            self.vent_at += (at - self.vent_at) * if triggers.rising || self.vent_at == 0.0 { 1.0 } else { slur };
        }
        let (delay, aux) = match p.exciter {
            Exciter::Reed | Exciter::DoubleReed | Exciter::Lips if p.apex_hz > 0.0 => {
                // Cone: main + apex round trips make one period of the bore fundamental.
                let apex = apex_delay(&p, period, played_hz, sr);
                let damp_delay = if p.apex_damp_hz > 0.0 { self.apex_lp.phase_delay(played_hz, sr) } else { 0.0 };
                let apex_eff = (apex - damp_delay).max(2.0);
                let main = if p.cup_hz > 0.0 && p.cup_z > 0.0 {
                    cup_cone_main_delay(&p, played_hz, period, apex_eff, self.loss_phase_delay(played_hz), sr)
                } else {
                    period - apex - loss_delay
                };
                (main, apex_eff)
            }
            // Cylinder closed by the valve: the period is two round trips.
            Exciter::Reed | Exciter::DoubleReed | Exciter::Lips => (0.5 * trips * period - loss_delay, 0.0),
            Exciter::Jet => {
                self.jet_lp.set_hz(f0 * JET_LP_HARMONIC, sr);
                // Stopped pipe (panpipe / siku): closed far end reflects positively, so a wave
                // makes two round trips per fundamental period (odd bore harmonics).
                let bore_trips = if p.stopped_pipe { 0.5 * period } else { period };
                let loop_delay = bore_trips - loss_delay - self.loop_dc.phase_delay(f0, sr);
                // Jet speed ∝ √pressure; transit time ∝ 1 / speed.
                let mid = 0.5 * (p.pressure_soft + p.pressure_full);
                let speed = (self.press.max(0.05 * mid) / mid).sqrt();
                let jet = p.jet_ratio * period / speed - self.jet_lp.phase_delay(f0, sr) - 1.0;
                (loop_delay, jet)
            }
            Exciter::Bowed => {
                // Figure-8 nut + bridge string loop: D_nut + D_bridge + loss_pd = period.
                // Bow shifts gently toward the bridge (sul ponticello) with breath & upward bend.
                let beta = (p.bow_position - 0.03 * drive - 0.01 * bend.max(0.0)).clamp(0.08, 0.24);
                let net = (period - loss_delay).max(4.0);
                let bridge = (beta * net).clamp(2.0, net - 2.0);
                let nut = (net - bridge).max(2.0);
                (nut, bridge)
            }
        };
        let max = self.bore.max_delay();
        // Buzz: a player's lips move at the note's pitch before the tube has answered, which on a
        // long tube takes many periods. It starts with the tongue, and anew with each slur, and
        // fades as the standing wave takes over.
        let brass = p.valve_stiffness > 0.0;
        self.buzz = if brass && p.buzz > 0.0 {
            let u = art.since_attack.min(self.since_slur) / BUZZ_PEAK_S.max(BUZZ_PEAK_TRIPS / bore_hz);
            if u < BUZZ_LASTS {
                p.buzz * u * (0.5 * (1.0 - u * u)).exp()
            } else {
                0.0
            }
        } else {
            0.0
        };
        // Pilot: a sine at the intended frequency driving the bore, as the player's voicing and
        // ear do. A little of it while the tongue opens; then the guard listens, and while the
        // oscillation is not on the fundamental (cracked to the octave or twelfth) it drives
        // harder until the note locks, then fades out.
        let pilot = if p.seed > 0.0
            && matches!(p.exciter, Exciter::Reed | Exciter::DoubleReed | Exciter::Lips | Exciter::Bowed)
        {
            let opening = if !brass && art.since_attack < PILOT_MAX_S {
                PILOT_OPEN_SHARE * 4.0 * self.open * (1.0 - self.open)
            } else {
                0.0
            };
            let cracked = gate
                && art.since_attack > (if brass { 0.10 } else { GUARD_DELAY_S })
                && self.guard_share() < GUARD_SHARE;
            // A note blown too softly to sound by itself gets a slight push that stays, instead of
            // dying away and being started again with a strong one.
            if triggers.rising {
                self.hold = 0.0;
            } else if gate && !brass && art.since_attack.min(self.since_slur) > HOLD_AFTER_S {
                let healthy = self.fundamental() / (HOLD_BELOW * self.press * self.press).max(1e-12);
                let fading = (1.0 - healthy).clamp(0.0, 1.0);
                self.hold += (HOLD_SHARE - self.hold) * fading * (1.0 - (-block_s / HOLD_S).exp());
            }
            let target = if cracked { 1.0 } else { 0.0 };
            let tau = if cracked { GUARD_ATTACK_S } else { GUARD_RELEASE_S };
            self.guard += (target - self.guard) * (1.0 - (-block_s / tau).exp());
            if brass {
                p.seed * p.valve_stiffness * 0.14 * (self.partial / 4.0).clamp(0.4, 2.0) * self.guard
            } else {
                p.seed * self.press * (opening + self.guard + self.hold)
            }
        } else {
            0.0
        };
        let target_dt = if p.exciter == Exciter::Lips { midi_hz(self.note_pitch + bend) / sr } else { played_hz / sr };
        self.pilot_dt = target_dt;
        let trim = by_note(&p.trim, self.note_pitch);
        self.trim += (trim - self.trim) * (1.0 - (-block_s / TRIM_S).exp());
        self.even += (p.even_gain(self.note_pitch) - self.even) * (1.0 - (-block_s / TRIM_S).exp());
        self.level = db_gain(p.dynamics_db * (drive - 1.0) + self.trim);
        if p.tilt_hz_soft > 0.0 && (drive - self.tilt_drive).abs() > 0.002 {
            let hz = tilt_hz(&p, drive);
            for lp in &mut self.tilt {
                lp.set_hz(hz, sr);
            }
            self.tilt_drive = drive;
        }
        Ctrl {
            delay: delay.clamp(2.0, max),
            aux: aux.clamp(2.0, max),
            pressure: self.press,
            opening: self.open,
            zeta,
            turbulence,
            air,
            loss,
            pilot,
            even: self.even,
            half: 0.5 * sr / played_hz,
            vent: self.vent_open,
            vent_at: self.vent_at,
        }
    }

    /// Reed (`sign` = 1, blown closed) or lips (`sign` = −1, blown open) on a cylinder or a
    /// two-branch cone. Returns (wave leaving toward the bell, relative flow for breath noise).
    #[inline]
    fn tick_valve(&mut self, c: &Ctrl, sign: f32) -> (f32, f32) {
        let p = self.profile;
        let stiff = if p.valve_stiffness > 0.0 { p.valve_stiffness } else { 1.0 };
        let cone = p.apex_hz > 0.0;
        let vented = p.vented();
        let (back, onward) = if vented { self.tick_vented(c) } else { (0.0, 0.0) };
        let mut tap = if vented { 0.0 } else { self.bore_tap(c.delay) };
        let steepen = p.steepen;
        if steepen > 0.0 {
            // Higher pressure arrives earlier (Hirschberg et al. 1996); cap the shock shift at
            // 18 % of the played period so the 8th–9th partials cannot fold over.
            let max_shift = (0.18 * self.sr / midi_hz(self.note_pitch)).min(0.25 * c.delay);
            // A shock grows with the way it runs, and high partials are blown softer than their
            // number suggests. Both are smooth: a kink here is a step in level between two notes.
            let length = if p.pedal_note > 0.0 { c.delay * midi_hz(p.pedal_note) / self.sr } else { 1.0 };
            let scale = length / (1.0 + (self.partial / STEEPEN_PARTIAL).powi(4)) * self.sr / STEEPEN_RATE;
            tap = self.bore_tap(c.delay - (steepen * scale * tap).clamp(-max_shift, max_shift));
        }
        let a_in = if vented { back } else { -c.loss * self.loss_tick(tap) };
        // Waves arriving at the valve; z is the bore impedance seen by the flow (two equal branches: ½).
        let (v, z, b_in) = if cone {
            let tap = self.aux.tap(c.aux);
            let b_in = -APEX_LOSS * if p.apex_damp_hz > 0.0 { self.apex_lp.tick(tap) } else { tap };
            (a_in + b_in, 0.5, b_in)
        } else {
            (2.0 * a_in, 1.0, 0.0)
        };
        let turb = c.turbulence * self.turb_lp.tick(self.noise.white() * self.noise_gain);
        // The air goes on whirling in the mouthpiece while the valve is closed.
        let steady = p.turbulence_steady;
        let whirl = if steady > 0.0 { steady.sqrt() * c.zeta * c.pressure * turb } else { 0.0 };
        let turb = if steady > 0.0 { (1.0 - steady).max(0.0).sqrt() * turb } else { turb };
        let gamma = c.pressure * (1.0 + turb);
        let x = self.valve_x[0];
        let h = (p.rest_opening + x).max(0.0);
        // Double reed: lenticular aperture between two arched blades scales as h^{3/2} near closure.
        let w = c.zeta * c.opening * if p.exciter == Exciter::DoubleReed { h * h.sqrt() } else { h };
        let (u, pm, drive_p) = if p.cup_hz > 0.0 {
            // Mouthpiece: lips → cup (compliance C) → throat (inertance L, resistance R) → bore.
            // The lip flow into the cup is solved implicitly with the cup pressure, the same
            // closed form as below with k = dt/C in place of the bore impedance.
            let w0 = std::f32::consts::TAU * p.cup_hz;
            let k = p.cup_z * w0 / self.sr;
            let lk = w0 / (p.cup_z * self.sr);
            let a = self.cup_p - k * self.cup_u;
            let delta = gamma - a;
            let kw = k * w;
            let root = 0.5 * ((kw * kw + 4.0 * delta.abs()).sqrt() - kw);
            let u_lips = delta.signum() * w * root;
            self.cup_p = gamma - delta.signum() * root * root;
            // The throat resistance also acts on the steady flow: the resulting cup pressure is
            // what keeps the lips from being blown wide open (tried AC-only: the lips lose their
            // operating point and stop oscillating).
            self.cup_u = flush((self.cup_u + lk * (self.cup_p - v)) / (1.0 + lk * (z + p.cup_r)));
            (u_lips, v + z * self.cup_u, self.cup_p)
        } else {
            // Flow u = W·sign(γ−p)·√|γ−p| with p = z·u + v, solved in closed form (GKV 2005).
            let w2 = w * w;
            let zw2 = z * w2;
            let delta = gamma - v;
            let u = delta.signum() * 0.5 * ((zw2 * zw2 + 4.0 * w2 * delta.abs()).sqrt() - zw2);
            let pm = z * u + v;
            (u, pm, pm)
        };
        let (sin, cos) = (std::f32::consts::TAU * self.pilot_phase).sin_cos();
        self.pilot_phase = (self.pilot_phase + self.pilot_dt).fract();
        // x''/ω² + q·x'/ω + x = ±(p − γ): a reed is pushed closed by the mouth pressure, lips open
        // (driven by the pressure just downstream: the mouthpiece cup if there is one).
        // With `valve_stiffness > 0`, scale the force by `opening` so the lips do not balloon open
        // behind a closed tongue before `note-on`, and clamp their maximum excursion like a player's
        // muscular aperture limit (preventing +12 dB attack surges and upper-partial foldover).
        let open_env = if p.valve_stiffness > 0.0 { c.opening.max(0.0).sqrt() } else { 1.0 };
        let buzz = if self.buzz > 0.0 { self.buzz * gamma * sin } else { 0.0 };
        let force = (sign * (drive_p - gamma) + buzz) * open_env / stiff;
        let next = (force + x * self.valve_k[0] - self.valve_x[1] * self.valve_k[1]) * self.valve_k[2];
        self.valve_x = [next.max(-p.rest_opening), x];
        let mut out = pm - a_in + whirl;
        let mut out_b = pm - b_in + whirl;
        let ear_p = if p.valve_stiffness > 0.0 { self.valve_x[0] } else { drive_p };
        let a = self.ear_a;
        self.ear[0] += a * (ear_p * cos - self.ear[0]);
        self.ear[1] += a * (ear_p * sin - self.ear[1]);
        self.ear[2] += a * (ear_p * ear_p - self.ear[2]);
        self.ear[3] += a * (ear_p - self.ear[3]);
        if c.pilot > 0.0 {
            out += c.pilot * sin;
            out_b += c.pilot * sin;
        }
        if vented {
            self.above[0].push(out);
        } else {
            self.bore.push(out);
        }
        if cone {
            self.aux.push(out_b);
        }
        self.last_out = out;
        (if vented { onward } else { out }, u.abs() / (c.zeta * c.pressure.max(0.1).sqrt()).max(1e-3))
    }

    /// Open–open pipe excited by a jet: the transit delay sets the phase, the edge (tanh) splits
    /// the jet, and the inverted jet flow feeds the pipe. With the transit near half a period the
    /// fundamental is in phase and the octave in anti-phase; a faster jet shortens the transit
    /// and pushes toward the octave, as overblowing does on a real flute.
    #[inline]
    fn tick_jet(&mut self, c: &Ctrl) -> (f32, f32) {
        let (gain, offset) = (self.profile.jet_gain, self.profile.jet_offset);
        let tap = self.bore_tap(c.delay);
        let lp = self.loss_tick(tap);
        // Open far end inverts (-1); stopped far end reflects in phase (+1).
        let end_sign = if self.profile.stopped_pipe { 1.0 } else { -1.0 };
        let p_in = end_sign * c.loss * self.loop_dc.tick(lp);
        // Acoustic velocity at the embouchure deflects the jet after its transit time.
        let v = self.last_out - p_in;
        self.aux.push(v);
        let speed = c.pressure.max(0.0).sqrt();
        let turb = c.turbulence * self.turb_lp.tick(self.noise.white() * self.noise_gain);
        let deflection = self.jet_lp.tick(self.aux.tap(c.aux)) * gain / speed.max(0.05) + offset + turb;
        let q = c.opening * speed * deflection.tanh();
        let out = -p_in - q;
        self.bore.push(out);
        self.last_out = out;
        (v, speed * c.opening)
    }

    /// Passive two-segment figure-8 bowed string (Smith): nut segment in `bore`, bridge segment
    /// in `aux`, with hyperbolic rosin slip-stick friction between them.
    #[inline]
    fn tick_bowed(&mut self, c: &Ctrl) -> (f32, f32) {
        let vn_in = -c.loss * self.loss_tick(self.bore_tap(c.delay));
        let vb_in = -0.997 * self.aux.tap(c.aux);
        let vh = vn_in + vb_in;
        let turb = c.turbulence * self.turb_lp.tick(self.noise.white() * self.noise_gain);
        let v_bow = c.pressure * (1.0 + turb);
        let dv = v_bow - vh;
        // Rosin stick-slip: sticks strongly near dv ≈ 0 (vh ≈ v_bow) and releases cleanly when
        // the large negative Helmholtz flyback corner arrives (|dv| ≈ v_bow / β).
        let vs = (0.65 * c.pressure).max(0.025);
        let ratio = dv / vs;
        let stick = (c.zeta * c.opening / (1.0 + ratio * ratio)).clamp(0.0, 0.94);
        let inject = 0.5 * stick * dv;
        let (sin, cos) = (std::f32::consts::TAU * self.pilot_phase).sin_cos();
        self.pilot_phase = (self.pilot_phase + self.pilot_dt).fract();
        let seed = c.pilot * 0.18 * sin;
        let out_nut = vb_in + inject + seed;
        let out_bridge = vn_in + inject + seed;
        let bridge_v = out_bridge - vb_in;
        let a = self.ear_a;
        self.ear[0] += a * (bridge_v * cos - self.ear[0]);
        self.ear[1] += a * (bridge_v * sin - self.ear[1]);
        self.ear[2] += a * (bridge_v * bridge_v - self.ear[2]);
        self.ear[3] += a * (bridge_v - self.ear[3]);
        self.bore.push(out_nut);
        self.aux.push(out_bridge);
        self.last_out = out_bridge;
        (bridge_v, v_bow * c.opening)
    }

    /// (pitch drift, level drift), each with roughly unit variance and a 1/f-like spectrum.
    fn drift(&mut self, block_s: f32) -> (f32, f32) {
        let (mut pitch, mut level) = (0.0, 0.0);
        for (k, &(hz, weight)) in DRIFT.iter().enumerate() {
            let a = 1.0 - (-std::f32::consts::TAU * hz * block_s).exp();
            let scale = 3f32.sqrt() * ((2.0 - a) / a).sqrt();
            let x = self.noise.white() * scale;
            self.pitch_drift[k] += (x - self.pitch_drift[k]) * a;
            let x = self.noise.white() * scale;
            self.level_drift[k] += (x - self.level_drift[k]) * a;
            pitch += self.pitch_drift[k] * weight;
            level += self.level_drift[k] * weight;
        }
        if self.profile.drift_hz > 0.0 {
            // Two more poles: lips and breath do not move any faster than that.
            let a = 1.0 - (-std::f32::consts::TAU * self.profile.drift_hz * block_s).exp();
            for (x, y) in [&mut pitch, &mut level].into_iter().zip(&mut self.drift_lp) {
                y[0] += (*x - y[0]) * a;
                y[1] += (y[0] - y[1]) * a;
                *x = y[1];
            }
        }
        (pitch, level)
    }
}

/// Main-branch delay (samples) on a two-branch cone with a Helmholtz mouthpiece cup so that
/// |Z_in| seen by the lips peaks at `played_hz` across the whole range, including above `cup_hz`
/// (standing in for the bell's compensation of the mouthpiece's effective length).
pub fn cup_cone_main_delay(p: &WgProfile, played_hz: f32, period: f32, apex: f32, loss_pd: f32, sr: f32) -> f32 {
    let wp = std::f32::consts::TAU * played_hz / sr;
    let w = played_hz / p.cup_hz;
    let omega_c = w / p.cup_z;
    let omega_l = p.cup_z * w;
    // As Z_bore sweeps through resonance, Y_in traces a circle centered at (1/2R, ωC); the
    // point closest to the origin (maximum |Z_in|) lies at throat+bore reactance X_opt.
    let x_opt = p.cup_r * (0.5 * (std::f32::consts::PI - (2.0 * p.cup_r * omega_c).atan())).tan();
    let b_bore = -1.0 / (x_opt - omega_l).abs().max(1e-4).copysign(x_opt - omega_l);
    let (sa, ca) = (-wp * apex).sin_cos();
    let (ra_re, ra_im) = (-APEX_LOSS * ca, -APEX_LOSS * sa);
    let den_a = ((1.0 + ra_re).powi(2) + ra_im * ra_im).max(1e-12);
    let ya_im = -2.0 * ra_im / den_a;
    let ym_im = b_bore - ya_im;
    let theta_base = wp * (period - apex);
    let theta_mod = 2.0 * 1.0f32.atan2(-ym_im);
    let turns = ((theta_base - theta_mod) / std::f32::consts::TAU).round();
    (theta_mod + std::f32::consts::TAU * turns) / wp.max(1e-6) - loss_pd
}

/// Phase delay (samples) of the reflection at the bore's mouthpiece end, relative to a closed
/// end: −arg R / ω with R = (Z − z)/(Z + z) and Z = jωL + R + 1/(jωC) (lips nearly closed).
/// Negative: the cup lengthens the loop.
fn cup_phase_delay(p: &WgProfile, hz: f32, z: f32, sr: f32) -> f32 {
    if p.cup_hz <= 0.0 || p.cup_z <= 0.0 {
        return 0.0;
    }
    let w = hz / p.cup_hz;
    // Z / (cup_z) = j(w − 1/w) + r, from L = cup_z/ω₀ and C = 1/(cup_z·ω₀).
    let (re, im) = (p.cup_r, p.cup_z * (w - 1.0 / w));
    let num = (re - z, im);
    let den = (re + z, im);
    let phase = num.1.atan2(num.0) - den.1.atan2(den.0);
    let phase = (phase + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
    -phase / (std::f32::consts::TAU * hz / sr)
}

/// Round-trip gain of the tube's walls: losses grow with length, ln g ∝ L·√f₀ ∝ f₀^-½.
fn wall_loss(p: &WgProfile, rel: f32) -> f32 {
    p.loss.powf(rel.clamp(0.125, 8.0).powf(-0.5))
}

/// What a key change that is to cost `loss` takes from each round trip at its middle. High notes make
/// more round trips in the same time; sharing the loss among them keeps the decay uniform across
/// registers, so that upper-register leaps do not extinguish. Brass takes it as given.
pub fn loss_per_trip(p: &WgProfile, loss: f32, hz: f32) -> f32 {
    if p.steepen > 0.0 {
        return loss;
    }
    let rel = (hz / midi_hz(p.ref_note)).clamp(0.25, 4.0);
    1.0 - (1.0 - loss.clamp(0.0, 0.999)).powf(1.0 / rel)
}

/// How open the embouchure is, relative to full breath.
fn embouchure_at(p: &WgProfile, drive: f32) -> f32 {
    p.zeta_soft + (1.0 - p.zeta_soft) * drive
}

/// The reed's resonance and damping: geometric interpolation from the softest breath to full.
fn reed_at(p: &WgProfile, drive: f32) -> (f32, f32) {
    let between = |soft: f32, full: f32| if soft > 0.0 { soft * (full / soft).powf(drive) } else { full };
    (between(p.reed_hz_soft, p.reed_hz), between(p.reed_q_soft, p.reed_q))
}

/// Round trip (samples) of a cone's missing tip.
fn apex_delay(p: &WgProfile, period: f32, played_hz: f32, sr: f32) -> f32 {
    (sr / p.apex_hz).max(p.apex_ratio * period).min(p.apex_max * sr / played_hz).max(2.0)
}

/// The reed's linearized reflection `(1 + z·Y_r) / (1 − z·Y_r)` around `x₀ = −γ`, `p₀ ≈ 0`, as
/// numerator and denominator. Single reed: `W(x) = ζ(1 + x)`; double reed: `W(x) = ζ(1 + x)^{3/2}`.
fn reed_reflection(
    hz: f32,
    gamma: f32,
    zeta: f32,
    reed_hz: f32,
    reed_q: f32,
    z: f32,
    double_reed: bool,
) -> [(f32, f32); 2] {
    let (y_re, y_im) = reed_admittance(hz, gamma, zeta, reed_hz, reed_q, double_reed);
    [(1.0 + z * y_re, z * y_im), (1.0 - z * y_re, -z * y_im)]
}

/// The admittance `Y_r` of that.
fn reed_admittance(hz: f32, gamma: f32, zeta: f32, reed_hz: f32, reed_q: f32, double_reed: bool) -> (f32, f32) {
    let g = gamma.clamp(0.05, 0.95);
    let h0 = 1.0 - g;
    let r = hz / reed_hz;
    let (hr_re, hr_im) = {
        let re = 1.0 - r * r;
        let im = reed_q * r;
        let den = (re * re + im * im).max(1e-12);
        (re / den, -im / den)
    };
    let (passive, active) = if double_reed {
        (-0.5 * zeta * h0 * h0.sqrt() / g.sqrt(), 1.5 * zeta * (h0 * g).sqrt())
    } else {
        (-0.5 * zeta * h0 / g.sqrt(), zeta * g.sqrt())
    };
    (passive + active * hr_re, active * hr_im)
}

/// Phase delay (samples) of `reed_reflection`. Compensating it keeps soft-reed lip damping
/// (`reed_hz_soft`, `reed_q_soft`) from pulling soft notes flat.
pub fn reed_phase_delay(
    hz: f32,
    gamma: f32,
    zeta: f32,
    reed_hz: f32,
    reed_q: f32,
    z: f32,
    double_reed: bool,
    sr: f32,
) -> f32 {
    if reed_hz <= 0.0 || zeta <= 0.0 || hz <= 0.0 {
        return 0.0;
    }
    let [num, den] = reed_reflection(hz, gamma, zeta, reed_hz, reed_q, z, double_reed);
    let phase = num.1.atan2(num.0) - den.1.atan2(den.0);
    let phase = (phase + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
    (-phase / (std::f32::consts::TAU * hz / sr)).clamp(-8.0, 20.0)
}

/// Blowing pressure at which a reed on a cylinder starts to sound: there its reflection makes up
/// for the round-trip `gain` of the tube at the played frequency.
fn speaking_pressure(hz: f32, gain: f32, zeta: f32, reed_hz: f32, reed_q: f32, double_reed: bool) -> f32 {
    let (mut low, mut high) = SPEAK_RANGE;
    for _ in 0..SPEAK_STEPS {
        let mid = 0.5 * (low + high);
        let [num, den] = reed_reflection(hz, mid, zeta, reed_hz, reed_q, 1.0, double_reed);
        let power = |(re, im): (f32, f32)| re * re + im * im;
        if power(num) * gain * gain > power(den) {
            high = mid;
        } else {
            low = mid;
        }
    }
    high
}

/// A value given on the grid of `WgProfile::tune`, between its points.
fn by_note(table: &[f32; TUNE_POINTS], note: f32) -> f32 {
    let x = ((note - TUNE_LOW) / TUNE_STEP).clamp(0.0, (TUNE_POINTS - 1) as f32);
    let i = (x as usize).min(TUNE_POINTS - 2);
    table[i] + (table[i + 1] - table[i]) * (x - i as f32)
}

/// The part of the output path that does not depend on breath, ready to be asked at many frequencies.
pub struct OutputPath {
    sr: f32,
    rad: OnePole,
    body: Vec<Biquad>,
}

impl OutputPath {
    pub fn new(p: &WgProfile, sr: f32) -> Self {
        let mut rad = OnePole::default();
        rad.set_hz(p.radiation_hz.max(1.0), sr);
        let peak = |f: &super::profile::Formant| {
            let mut b = Biquad::default();
            b.set_peak(f.hz, f.db, f.octaves, sr);
            b
        };
        Self { sr, rad, body: p.body.iter().filter(|f| f.db != 0.0).map(peak).collect() }
    }

    pub fn gain(&self, hz: f32) -> f32 {
        self.rad.highpass_magnitude(hz, self.sr) * self.body.iter().map(|b| b.magnitude(hz, self.sr)).product::<f32>()
    }
}

/// Gain of the breath tilt at `drive`, by frequency.
pub fn tilt_gain(p: &WgProfile, drive: f32, sr: f32) -> impl Fn(f32) -> f32 {
    let mut lp = OnePole::default();
    let on = p.tilt_hz_soft > 0.0;
    if on {
        lp.set_hz(tilt_hz(p, drive), sr);
    }
    move |hz| if on { lp.lowpass_magnitude(hz, sr).powi(2) } else { 1.0 }
}

/// Corner of the breath tilt: geometric interpolation by drive.
fn tilt_hz(p: &WgProfile, drive: f32) -> f32 {
    p.tilt_hz_soft * (p.tilt_hz_full / p.tilt_hz_soft.max(1.0)).powf(drive.clamp(0.0, 1.0))
}

fn db_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// Partials a trumpeter uses (the 7th and 11th are out of tune on real instruments).
const PARTIALS: [f32; 10] = [2.0, 3.0, 4.0, 5.0, 6.0, 8.0, 9.0, 10.0, 12.0, 16.0];

/// Brass fingering for a sounding note: (bore pitch, partial). Fewest valves first, as players
/// do. Outside the instrument the bore is extrapolated so every note still speaks.
pub fn brass_fingering(note: f32, pedal: f32, max_partial: u8) -> (f32, f32) {
    let usable = PARTIALS.iter().copied().filter(|&k| k <= max_partial.max(2) as f32);
    for valves in 0..=6 {
        let bore = pedal - valves as f32;
        for k in usable.clone() {
            if (bore + 12.0 * k.log2() - note).abs() < 0.3 {
                return (note - 12.0 * k.log2(), k);
            }
        }
    }
    // Below the 1-2-3 combination: longer virtual tubing on the 2nd partial. Above: the highest partial.
    let k = if note < pedal + 12.0 { 2.0 } else { usable.fold(2.0, f32::max) };
    (note - 12.0 * k.log2(), k)
}

/// Continuous slide brass (trombone / slide flugel): picks a smooth playable partial and slides
/// the bore continuously within up to 7 slide positions.
fn slide_fingering(note: f32, pedal: f32, max_partial: u8) -> (f32, f32) {
    let usable = PARTIALS.iter().copied().filter(|&k| k <= max_partial.max(2) as f32);
    for k in usable.clone() {
        let bore = note - 12.0 * k.log2();
        if bore <= pedal + 0.5 && bore >= pedal - 6.5 {
            return (bore, k);
        }
    }
    let k = if note < pedal + 12.0 { 2.0 } else { usable.fold(2.0, f32::max) };
    (note - 12.0 * k.log2(), k)
}

#[cfg(test)]
mod tests;
