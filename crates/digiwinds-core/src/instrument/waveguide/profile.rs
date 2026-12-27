//! Waveguide instrument descriptions: plain data, one per family, with the same ids as the
//! spectral profiles so an instrument can be A/B'd across engines.
//!
//! Units are physical where the model allows it: Hz, ms, and the dimensionless blowing
//! pressure γ = p_mouth / p_closing of the reed literature (Dalmont, Gilbert & Ollivier 2003).
//!
//! The waveguide sounds people play are the documents in `sounds/`. The instruments below are what those
//! started from; only the tests and examples of this crate use them.

use super::super::profile::Formant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exciter {
    /// Single reed, blown closed: clarinet (cylinder) and saxophone (cone, `apex_hz` > 0).
    Reed,
    /// Symmetrical two-blade lenticular reed on a narrow cone + staple/bocal: oboe and bassoon
    /// (Almeida, Vergez & Caussé 2007). Both central gap height and lateral slit width shrink
    /// together near closure, so open area scales as `(1 + x)^{3/2}`.
    DoubleReed,
    /// Air jet against an edge: flute, shakuhachi, and stopped-pipe panpipes.
    Jet,
    /// Lips, blown open, tuned near a bore resonance: brass.
    Lips,
    /// Passive two-segment Helmholtz slip-stick bowed string driven by breath as bow speed/force.
    Bowed,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WgProfile {
    pub id: &'static str,
    pub name: &'static str,
    pub exciter: Exciter,
    /// Sounding range (MIDI) of the real instrument; the model plays outside it, less reliably.
    pub low_note: u8,
    pub high_note: u8,
    /// Pitch at which the per-pitch scalings are 1.
    pub ref_note: f32,
    /// First note of the upper register (for the articulator); 0 = none.
    pub register_break: u8,

    // Breath -> blowing pressure.
    /// Pressure at the softest breath that sounds and at full breath. Reeds: γ (oscillation
    /// starts near 1/3, the reed beats from 1/2, closes at 1). Jet and lips: relative.
    pub pressure_soft: f32,
    pub pressure_full: f32,
    /// Reeds: how far above the point where the note starts to sound the softest breath plays it,
    /// as a player does (0 = not looked at, which leaves some notes silent or held by the guard).
    /// A cylinder gets more pressure, and `tune` fades out toward that point; a cone gets a wider
    /// embouchure.
    pub speak: f32,
    /// Pressure follows breath^curve.
    pub breath_curve: f32,

    // Bore.
    /// Reflection gain per round trip at `ref_note` (wall and radiation losses).
    pub loss: f32,
    /// Corner of the reflection low-pass, fixed in Hz: tone-hole lattice cutoff or bell cutoff.
    pub loss_hz: f32,
    /// Cone: first null of the missing-apex branch (c / 2·x₁). 0 = cylinder.
    pub apex_hz: f32,
    /// Cone: low-pass inside the apex branch (0 = none). A real mouthpiece is a lossy volume,
    /// not an open pipe: the missing-apex equivalence holds at low frequencies only, and
    /// without damping the branch shorts the mouthpiece at multiples of `apex_hz` (a hole at
    /// every third harmonic of high sax notes that recordings do not show).
    pub apex_damp_hz: f32,
    /// Cone: shortest apex branch as a fraction of the whole bore. A fixed apex makes the
    /// fundamental's impedance peak vanish on low notes (it scales as sin²(π·x₁/(L+x₁))); this
    /// floor keeps it playable, as the mouthpiece volume does on a real saxophone.
    pub apex_ratio: f32,
    /// Cone: longest apex branch as a fraction of the period. The branch shorts the mouthpiece
    /// at multiples of 1/fraction × f0, so this sets which harmonic of the highest notes it
    /// removes (0.35 → the 3rd; 0.2 → the 5th).
    pub apex_max: f32,
    /// Cylinder: width of the register hole relative to the bore (a clarinet's: 0.2). From
    /// `register_break` the hole opens and the tube is that of the note a twelfth below, played in
    /// its second register. 0 = no hole: every note is the lowest of a tube of its own.
    pub vent: f32,

    // Reed.
    /// Embouchure parameter ζ (reed or lip opening × channel admittance) at full breath.
    pub zeta: f32,
    /// ζ at the softest breath relative to `zeta`: players close the embouchure for pp, which
    /// keeps the valve near threshold (dark) and opens it for ff (bright, beating). 1 = fixed.
    pub zeta_soft: f32,
    pub reed_hz: f32,
    /// Reed damping (q = 1/Q).
    pub reed_q: f32,
    /// The reed at the softest breath, where the lip presses on it (0 = as at full breath):
    /// a lower resonance and more damping make it a slower valve, which rounds the corners of
    /// the Helmholtz wave (darker, as soft reed playing is). Interpolated by drive.
    pub reed_hz_soft: f32,
    pub reed_q_soft: f32,

    // Jet.
    /// Jet transit time over the period at mid breath; ~0.5 keeps the fundamental in phase.
    pub jet_ratio: f32,
    /// Jet offset from the edge: even harmonics.
    pub jet_offset: f32,
    pub jet_gain: f32,

    // Lips: an outward-striking valve (blown open) with `reed_q` as its damping.
    /// Lowest open partial of the bore (B♭ trumpet: B♭2 = 46); valves lower it by 1–6 semitones.
    pub pedal_note: f32,
    pub max_partial: u8,
    /// Lip resonance over the played frequency (outward-striking valves play slightly above it).
    pub lip_ratio: f32,
    /// Valve opening at rest relative to the reed's (1): lips rest nearly closed.
    pub rest_opening: f32,
    /// Pressure scale of valve stiffness (`x` opens by 1 per `valve_stiffness` units of pressure;
    /// 0 = 1.0, the reed normalization where mouth pressure = 1 closes the reed). Outward-striking
    /// lips rest nearly closed (`rest_opening` ≪ 1) and open across a gentler spring scale so the
    /// active lip admittance overcomes the orifice's passive damping across the whole range.
    pub valve_stiffness: f32,
    /// Valve travel time.
    pub valve_ms: f32,
    /// Mouthpiece (brass): a Helmholtz resonator between lips and bore, the cup volume as a
    /// compliance and the throat/backbore as an inertance. `cup_hz` is its "pop tone"
    /// (trumpet ≈ 800 Hz, Benade); 0 = no mouthpiece (the lips face the bore directly).
    pub cup_hz: f32,
    /// Its characteristic impedance √(L/C) relative to the bore's: how strongly it raises
    /// the impedance peaks near `cup_hz` (measured: 3–6× for a trumpet).
    pub cup_z: f32,
    /// Throat resistance (viscous loss, turbulence) relative to the bore impedance.
    pub cup_r: f32,
    /// Nonlinear propagation (brassiness): positive pressure travels faster, so the wave
    /// steepens toward a shock on its way down the bore. Samples of delay (at 48 kHz) per unit
    /// pressure.
    pub steepen: f32,

    // Expression.
    /// Relative ζ change per semitone of bite vibrato (reed): negative = more open when flat.
    pub vibrato_zeta: f32,
    /// Relative pressure change per semitone of vibrato (flute breath vibrato).
    pub vibrato_pressure: f32,

    // Noise.
    /// Turbulence injected at the exciter, resonated by the bore.
    pub turbulence: f32,
    /// Share (0..1) of it that enters behind the reed or the lips. The rest is part of the blowing
    /// pressure, so the valve chops it in time with the tone. The noise of a recorded clarinet hardly
    /// pulses: 0.95.
    pub turbulence_steady: f32,
    /// Breath noise heard directly (not resonated).
    pub air: f32,
    pub air_hz: f32,

    // Articulation.
    /// Tongue release time of a soft attack (a hard tongue releases faster).
    pub tongue_ms: f32,
    /// Pressure overshoot of a tongued attack (built up behind the tongue), and its decay.
    pub accent: f32,
    pub accent_ms: f32,
    /// Pilot at the tongue release, relative to the blowing pressure: a sine at the fingered
    /// period drives the bore while the tongue opens (0 = none). Conical reeds are multistable
    /// (fundamental, octave, twelfth); a player's voicing picks the regime, and the pilot does
    /// the same. It follows the opening, so it adds no click.
    ///
    /// Lips have [`WgProfile::buzz`] for this; for them it only sets how hard the regime guard pushes.
    pub seed: f32,
    /// Lips: how strongly the player buzzes the note while the tube has not answered yet, at the
    /// tongue release and at slurs: force on the lips relative to the blowing pressure.
    pub buzz: f32,
    /// Voicing at the attack: the loop's loss corner starts just above the fundamental and opens
    /// to `loss_hz` over this time, so the oscillation starts on the fundamental (a conical
    /// bore also supports the octave and twelfth; players select by voicing) and the spectrum
    /// fills in from the bottom. 0 = off.
    pub voicing_ms: f32,
    /// Voicing time ∝ drive^-exp at the attack: louder attacks fill in faster (recordings:
    /// clarinet 54 ms at mf, 20 ms at ff). 0 = the same at every dynamic.
    pub voicing_drive_exp: f32,
    /// Extra turbulence right after a hard tongue.
    pub tongue_noise: f32,
    pub tongue_noise_ms: f32,
    /// Step slur: tone-hole change time (10 → 90 %).
    pub slur_ms: f32,
    /// Loop loss at the middle of a key change (0..1; the partly open hole radiates, the
    /// moving pad and finger add turbulence): steps, leaps (> 2.5 st), and octaves (same
    /// fingering on sax and brass: the register key or a lip slur; a real fingering change on
    /// the flute). Fitted to the recordings' slur dips.
    pub key_loss: f32,
    pub leap_loss: f32,
    pub octave_loss: f32,
    /// How long the disturbance of a leap or octave lasts (the switch itself takes ~4 ms;
    /// a step's lasts `slur_ms`).
    pub leap_ms: f32,
    pub release_ms: f32,
    pub scoop_cents: f32,
    pub scoop_ms: f32,

    // Pitch.
    pub bend_range: f32,
    pub jitter_cents: f32,
    /// Relative pressure jitter.
    pub jitter_pressure: f32,
    /// Fastest that the two may waver, Hz (0 = no limit). Without one the wavering has a tail of fast
    /// parts, which a long tube turns into noise between the harmonics.
    pub drift_hz: f32,
    /// Measured tuning correction in cents at MIDI notes `TUNE_LOW + i·TUNE_STEP` (linear in
    /// between); written by `waveguide_probe --calibrate` and `dw-lab fit`. The loop's own filter delays are
    /// compensated analytically; this takes out what the nonlinear exciter adds.
    pub tune: [f32; TUNE_POINTS],

    // Output.
    /// Level span from the softest breath to full breath, applied to the radiated sound. The
    /// timbre change is the model's own; reeds that oscillate at full amplitude as soon as they
    /// start (an inverse bifurcation: saxophone, lips) need this for the measured pp → ff span.
    pub dynamics_db: f32,
    /// Level correction in dB, on the grid of `tune`; set by `dw-lab fit`. The model
    /// gets louder towards the top by itself, and a player expects even registers.
    pub trim: [f32; TUNE_POINTS],
    /// Brightness that follows breath (Worman's rule) on the radiated sound: a 2-pole low-pass
    /// whose corner moves from `tilt_hz_soft` (softest breath) to `tilt_hz_full`; 0 = off. Stands
    /// in for the soft-playing rounding of the reed's closure (lip damping) that the valve
    /// model does not yet produce; fitted to recordings with the rest of the output path.
    pub tilt_hz_soft: f32,
    pub tilt_hz_full: f32,
    /// Even harmonics against the odd ones, below and from `register_break` (everywhere without
    /// one), as they are radiated. A stand-in: a real bore with its holes is less symmetrical than
    /// the model's, more so in the upper register.
    pub even_low_db: f32,
    pub even_high_db: f32,
    /// The two act on the 2nd harmonic alone. That is the one the model gets wrong: recorded 4th, 6th…
    /// lie between their neighbours as the model's do, whatever the instrument.
    pub even_second: bool,
    /// First-order high-pass of radiation (tone holes / bell pass highs).
    pub radiation_hz: f32,
    /// Fixed body resonances on the radiated sound (dB = 0 disables).
    pub body: [Formant; 3],
    pub room: f32,
    pub gain: f32,

    // Extended physical-model topology fields (false / 0 = baseline acoustic models).
    /// Closed far end on a jet pipe (quarter-wave stopped pipe, odd bore harmonics: panpipe / siku).
    pub stopped_pipe: bool,
    /// Continuous trombone-like slide bore on lip-excited brass (no discrete valve jumps).
    pub continuous_slide: bool,
    /// Computes the tube and what drives it at twice the device's rate (up to 48 kHz). Loud brass
    /// makes overtones beyond what the rate holds; they come back as tones between the harmonics.
    pub double_rate: bool,
    /// Pitch shift in cents from mf (drive 0.6) to full breath (shakuhachi meri/kari, fipple rise).
    pub breath_pitch_cents: f32,
    /// Fractional bow contact point from the bridge (0.08..0.22) for `Exciter::Bowed`.
    pub bow_position: f32,
}

macro_rules! numeric_fields {
    ($($field:ident)*) => {
        impl WgProfile {
            /// Sets a numeric field by its name, for experiments and search.
            pub fn set_field(&mut self, field: &str, value: f32) -> Result<(), String> {
                match field {
                    $(stringify!($field) => self.$field = value,)*
                    _ => return Err(format!("unknown field {field}")),
                }
                Ok(())
            }

            pub fn field(&self, field: &str) -> Option<f32> {
                match field {
                    $(stringify!($field) => Some(self.$field),)*
                    _ => None,
                }
            }
        }
    };
}

numeric_fields! {
    ref_note pressure_soft pressure_full breath_curve loss loss_hz
    apex_hz apex_damp_hz apex_ratio apex_max zeta zeta_soft
    reed_hz reed_q reed_hz_soft reed_q_soft jet_ratio jet_offset
    jet_gain pedal_note lip_ratio rest_opening valve_stiffness valve_ms
    cup_hz cup_z cup_r steepen vibrato_zeta vibrato_pressure
    turbulence air air_hz tongue_ms accent accent_ms
    seed buzz voicing_ms voicing_drive_exp tongue_noise tongue_noise_ms slur_ms
    key_loss leap_loss octave_loss leap_ms release_ms scoop_cents
    scoop_ms bend_range jitter_cents jitter_pressure dynamics_db tilt_hz_soft
    tilt_hz_full radiation_hz room gain breath_pitch_cents bow_position
    even_low_db even_high_db vent drift_hz speak turbulence_steady
}

impl WgProfile {
    /// Is there a register hole that the model can open?
    pub fn vented(&self) -> bool {
        self.vent > 0.0 && self.apex_hz <= 0.0 && self.exciter == Exciter::Reed && self.register_break > 0
    }

    /// What `even_low_db` or `even_high_db` makes of the even harmonics of `note`.
    pub fn even_gain(&self, note: f32) -> f32 {
        let upper = self.register_break > 0 && note >= f32::from(self.register_break) - 0.5;
        super::db_gain(if upper { self.even_high_db } else { self.even_low_db })
    }

    /// What they make of harmonic `k` of `note`.
    pub fn harmonic_gain(&self, note: f32, k: usize) -> f32 {
        let gain = self.even_gain(note);
        match k % 2 {
            0 if self.even_second => {
                // The band-pass of `render_block`, by harmonic.
                let off = SECOND_Q * (k as f32 / 2.0 - 2.0 / k as f32);
                let share = 1.0 / (1.0 + off * off);
                (1.0 + (gain - 1.0) * share).hypot((gain - 1.0) * share * off)
            }
            0 => gain,
            _ => 1.0,
        }
    }

    /// Rate of the loop on a device of this rate.
    pub fn loop_rate(&self, sample_rate: f32) -> f32 {
        if self.double_rate && sample_rate < MAX_DOUBLED_RATE {
            2.0 * sample_rate
        } else {
            sample_rate
        }
    }
}

/// Width of `even_second`: enough to follow a slur, little left at the 4th harmonic.
pub(super) const SECOND_Q: f32 = 1.5;
/// A device this fast needs no `double_rate`.
const MAX_DOUBLED_RATE: f32 = 64_000.0;

/// Breath (CC2) at which `tune` is measured.
pub const TUNED_BREATH: u8 = 80;
pub const TUNE_POINTS: usize = 14;
pub const TUNE_LOW: f32 = 24.0;
pub const TUNE_STEP: f32 = 6.0;

/// B♭ clarinet: cylinder closed by the reed (odd harmonics low), tone-hole cutoff ~1.5 kHz.
pub static WG_CLARINET: WgProfile = WgProfile {
    id: "clarinet",
    name: "Clarinet",
    exciter: Exciter::Reed,
    low_note: 50,
    high_note: 89,
    ref_note: 62.0,
    register_break: 69,
    pressure_soft: 0.352,
    pressure_full: 0.810,
    speak: 0.02,
    breath_curve: 0.8,
    loss: 0.967,
    loss_hz: 1081.2,
    apex_hz: 0.0,
    apex_damp_hz: 0.0,
    apex_ratio: 0.0,
    apex_max: 0.35,
    vent: 0.0,
    zeta: 0.329,
    zeta_soft: 0.933,
    reed_hz: 2289.7,
    reed_q: 0.468,
    reed_hz_soft: 2304.0,
    reed_q_soft: 0.760,
    jet_ratio: 0.0,
    jet_offset: 0.0,
    jet_gain: 0.0,
    pedal_note: 0.0,
    max_partial: 0,
    lip_ratio: 1.0,
    rest_opening: 1.0,
    valve_stiffness: 0.0,
    valve_ms: 0.0,
    cup_hz: 0.0,
    cup_z: 0.0,
    cup_r: 0.0,
    steepen: 0.0,
    vibrato_zeta: -0.1,
    vibrato_pressure: 0.0,
    turbulence: 0.022,
    air: 0.009,
    air_hz: 3000.0,
    tongue_ms: 5.0,
    seed: 0.0,
    buzz: 0.0,
    voicing_ms: 30.0,
    voicing_drive_exp: 3.2,
    accent: 0.0,
    accent_ms: 40.0,
    tongue_noise: 0.0,
    tongue_noise_ms: 15.0,
    slur_ms: 11.2,
    key_loss: 0.156,
    leap_loss: 0.562,
    octave_loss: 0.281,
    leap_ms: 15.0,
    release_ms: 40.0,
    scoop_cents: 4.0,
    scoop_ms: 20.0,
    bend_range: 2.0,
    jitter_cents: 1.0,
    jitter_pressure: 0.002,
    drift_hz: 0.0,
    turbulence_steady: 0.0,
    tune: [-6.2, -6.2, -6.2, -6.2, -6.2, -8.2, -9.7, -8.8, -5.1, -4.1, -21.9, -50.5, -50.5, -50.5],
    dynamics_db: 5.39,
    trim: [0.0; TUNE_POINTS],
    tilt_hz_soft: 0.0,
    tilt_hz_full: 10778.9,
    even_low_db: 0.0,
    even_high_db: 0.0,
    radiation_hz: 1508.9,
    body: [
        Formant { hz: 215.6, db: 11.61, octaves: 1.078 },
        Formant { hz: 3990.0, db: 3.47, octaves: 1.409 },
        Formant { hz: 2132.1, db: 5.79, octaves: 1.499 },
    ],
    room: 0.22,
    gain: 1.15,
    stopped_pipe: false,
    continuous_slide: false,
    double_rate: false,
    even_second: false,
    breath_pitch_cents: 0.0,
    bow_position: 0.135,
};

/// E♭ alto saxophone: a truncated cone, modeled exactly as the main bore in parallel with a
/// short open branch for the missing apex (Dalmont's "cylindrical saxophone"). Its resonances
/// are harmonic; the branch puts a fixed spectral null at `apex_hz`.
pub static WG_ALTO_SAX: WgProfile = WgProfile {
    id: "alto-sax",
    name: "Alto sax",
    exciter: Exciter::Reed,
    low_note: 49,
    high_note: 80,
    ref_note: 60.0,
    register_break: 65,
    pressure_soft: 0.42,
    pressure_full: 0.55,
    speak: 0.0,
    breath_curve: 0.7,
    loss: 0.95,
    loss_hz: 3000.0,
    apex_hz: 700.0,
    zeta: 0.85,
    reed_hz: 8000.0,
    reed_q: 0.5,
    vibrato_zeta: -0.15,
    turbulence: 0.01,
    air: 0.011,
    air_hz: 3000.0,
    tongue_ms: 14.0,
    accent: 0.0,
    accent_ms: 60.0,
    tongue_noise: 0.0,
    tongue_noise_ms: 18.0,
    slur_ms: 16.0,
    release_ms: 45.0,
    scoop_cents: 18.0,
    scoop_ms: 35.0,
    jitter_cents: 3.0,
    jitter_pressure: 0.008,
    drift_hz: 0.0,
    turbulence_steady: 0.0,
    radiation_hz: 1396.9,
    room: 0.2,
    zeta_soft: 0.25,
    dynamics_db: 13.48,
    gain: 2.5513,
    seed: 0.3,
    tune: [-2.4, -2.4, -2.4, -2.4, -2.4, -3.7, -5.2, -1.1, 3.4, 12.8, 12.8, 12.8, 12.8, 12.8],
    apex_max: 0.5,
    apex_damp_hz: 1000.0,
    tilt_hz_soft: 0.0,
    tilt_hz_full: 7273.8,
    body: [
        Formant { hz: 1054.5, db: -9.27, octaves: 0.656 },
        Formant { hz: 5244.9, db: -10.10, octaves: 0.577 },
        Formant { hz: 5970.0, db: 8.21, octaves: 1.251 },
    ],
    key_loss: 0.344,
    leap_loss: 0.719,
    octave_loss: 0.047,
    leap_ms: 15.0,
    voicing_ms: 30.0,
    voicing_drive_exp: 1.5,
    reed_hz_soft: 2500.0,
    reed_q_soft: 2.0,
    ..WG_CLARINET
};

const TENOR_SCALE: f32 = 0.749;

/// B♭ tenor saxophone: the alto scaled down a fourth.
pub static WG_TENOR_SAX: WgProfile = WgProfile {
    id: "tenor-sax",
    name: "Tenor sax",
    low_note: 44,
    high_note: 75,
    ref_note: 55.0,
    register_break: 60,
    loss_hz: 3000.0 * TENOR_SCALE,
    apex_hz: 700.0 * TENOR_SCALE,
    reed_hz: 8000.0 * TENOR_SCALE,
    reed_hz_soft: 2500.0 * TENOR_SCALE,
    radiation_hz: 1396.9 * TENOR_SCALE,
    tune: [-1.8, -1.8, -1.8, -1.8, -2.5, -3.5, -0.3, 1.9, 8.2, 19.1, 19.1, 19.1, 19.1, 19.1],
    tilt_hz_soft: 0.0,
    body: [
        Formant { hz: 1054.5 * TENOR_SCALE, db: -9.27, octaves: 0.656 },
        Formant { hz: 5244.9 * TENOR_SCALE, db: -10.10, octaves: 0.577 },
        Formant { hz: 5970.0 * TENOR_SCALE, db: 8.21, octaves: 1.251 },
    ],
    ..WG_ALTO_SAX
};

/// Concert flute: open–open bore driven by a jet whose transit time sets the phase.
pub static WG_FLUTE: WgProfile = WgProfile {
    id: "flute",
    name: "Flute",
    exciter: Exciter::Jet,
    low_note: 60,
    high_note: 96,
    ref_note: 72.0,
    register_break: 74,
    pressure_soft: 0.3,
    pressure_full: 1.0,
    speak: 0.0,
    breath_curve: 1.0,
    loss: 0.97,
    // The embouchure hole and open tone holes radiate little below this: high notes need it.
    loss_hz: 8000.0,
    apex_hz: 0.0,
    jet_ratio: 0.5,
    jet_offset: 0.8,
    jet_gain: 0.15,
    vibrato_zeta: 0.0,
    vibrato_pressure: 0.06,
    turbulence: 0.1,
    air: 1.25,
    air_hz: 5000.0,
    tongue_ms: 3.939,
    accent: 0.062,
    accent_ms: 19.435,
    tongue_noise: 0.931,
    tongue_noise_ms: 20.0,
    slur_ms: 19.3,
    release_ms: 60.0,
    scoop_cents: 0.0,
    scoop_ms: 20.0,
    jitter_cents: 4.0,
    jitter_pressure: 0.0,
    drift_hz: 0.0,
    turbulence_steady: 0.0,
    radiation_hz: 2877.4,
    room: 0.25,
    gain: 0.0267,
    dynamics_db: 8.38,
    tune: [-3.6, -3.6, -3.6, -3.6, -3.6, -3.6, -3.0, -2.9, -3.0, -3.6, -5.0, -7.7, -15.1, -15.1],
    tilt_hz_soft: 1591.0,
    tilt_hz_full: 18039.9,
    body: [
        Formant { hz: 500.2, db: -1.42, octaves: 1.072 },
        Formant { hz: 1586.3, db: 1.74, octaves: 0.917 },
        Formant { hz: 5689.6, db: -0.96, octaves: 0.965 },
    ],
    key_loss: 0.094,
    leap_loss: 0.250,
    octave_loss: 0.141,
    leap_ms: 30.0,
    voicing_drive_exp: 0.0,
    ..WG_CLARINET
};

/// B♭ trumpet: lips tuned near the played partial of a valve-selected bore. The bore is the
/// same two-branch model as the sax (harmonic resonances); notes that share a valve combination
/// slur by lip (the oscillation jumps partial), others change bore length.
///
/// Lips, bore, mouthpiece and articulation were fitted together to Iowa MIS trumpet (99 notes) and
/// to staying on the note (a joint search): shape error 2.9 dB, 0.1 % failing in `scan_stability`.
/// `cup_hz` is an effective value: a real mouthpiece pops near 800 Hz, but the search did worse from
/// there. `breath_curve`, `dynamics_db`, `gain` and `trim` make it as loud as the spectral trumpet at
/// each breath; without them it is loud and bright from soft breath on.
pub static WG_TRUMPET: WgProfile = WgProfile {
    id: "trumpet",
    name: "Trumpet",
    exciter: Exciter::Lips,
    low_note: 52,
    high_note: 84,
    ref_note: 67.0,
    register_break: 0,
    pressure_soft: 4.07,
    pressure_full: 7.906,
    speak: 0.0,
    breath_curve: 1.5,
    loss: 0.8915,
    loss_hz: 6196.3,
    apex_hz: 6000.0,
    pedal_note: 46.0,
    max_partial: 10,
    lip_ratio: 0.7451,
    valve_ms: 3.0,
    vibrato_zeta: 0.0,
    vibrato_pressure: 0.0,
    turbulence: 0.002,
    air: 0.0018,
    air_hz: 3000.0,
    tongue_ms: 18.25,
    accent: -0.7,
    accent_ms: 58.0,
    voicing_ms: 18.03,
    tongue_noise: 1.538,
    tongue_noise_ms: 15.0,
    slur_ms: 12.82,
    release_ms: 35.0,
    scoop_cents: 12.0,
    scoop_ms: 20.0,
    jitter_cents: 2.0,
    jitter_pressure: 0.008,
    drift_hz: 0.0,
    turbulence_steady: 0.0,
    radiation_hz: 2829.3,
    room: 0.22,
    apex_ratio: 0.1404,
    zeta: 0.3928,
    reed_q: 0.1,
    rest_opening: 0.0,
    valve_stiffness: 3.15,
    dynamics_db: 8.0,
    trim: [5.8, 5.8, 5.8, 5.8, 5.8, 3.6, -0.7, 1.2, 0.1, -3.7, -6.2, -6.2, -6.2, -6.2],
    gain: 0.33,
    tune: [-23.6, -23.6, -23.6, -23.6, -23.6, -14.2, -9.9, -9.5, -10.9, -9.5, -17.2, -36.0, -36.0, -36.0],
    seed: 0.5,
    buzz: 0.2972,
    steepen: 15.6,
    tilt_hz_soft: 625.4,
    tilt_hz_full: 9685.8,
    body: [
        Formant { hz: 205.7, db: -11.89, octaves: 1.203 },
        Formant { hz: 1779.9, db: 9.74, octaves: 1.500 },
        Formant { hz: 1272.0, db: 14.95, octaves: 1.331 },
    ],
    cup_hz: 1709.8,
    cup_z: 3.569,
    cup_r: 2.184,
    key_loss: 0.0,
    leap_loss: 0.6425,
    octave_loss: 0.0,
    leap_ms: 28.79,
    voicing_drive_exp: 0.0,
    zeta_soft: 1.0,
    ..WG_CLARINET
};

/// French horn (B1–F5): the B♭ side of a double horn. Low notes lengthen the tube, as its F side does.
///
/// Fitted like [`WG_TRUMPET`], to Iowa MIS horn (96 notes) and the shapes of 35 Philharmonia notes:
/// shape error 3.1 dB, 0.8 % failing, nearly all wide slurs down and fast tonguing in the low register.
/// `loss`, `buzz`, `accent` and what shapes the slurs were then moved by hand, and the low end of `trim`
/// raised, from the same measures. `loss_hz` and `reed_q` ended at the edge of the searched range.
///
/// Less resistance in the cup, or lips that open wider, give it two ways of vibrating, several dB or
/// 30 cents apart, and it changes between them from one note or breath to the next.
pub static WG_FRENCH_HORN: WgProfile = WgProfile {
    id: "french-horn",
    name: "French horn",
    low_note: 35,
    high_note: 77,
    ref_note: 57.0,
    pedal_note: 34.0,
    max_partial: 12,
    loss_hz: 9000.0,
    apex_hz: 6000.0,
    // A deep funnel: lower than a trumpet's cup, and less of a resonator (start value 900 Hz).
    cup_hz: 840.6,
    cup_z: 2.057,
    cup_r: 1.404,
    radiation_hz: 2990.8,
    tilt_hz_soft: 202.3,
    tilt_hz_full: 4933.3,
    body: [
        Formant { hz: 480.6, db: 13.44, octaves: 1.422 },
        Formant { hz: 917.3, db: 14.72, octaves: 1.445 },
        Formant { hz: 279.8, db: 12.83, octaves: 1.269 },
    ],
    breath_curve: 0.85,
    trim: [15.0, 15.0, 12.5, 4.0, -0.5, 0.9, -1.2, -4.4, -6.8, -6.1, -6.1, -6.1, -6.1, -6.1],
    gain: 0.146,
    pressure_soft: 7.604,
    pressure_full: 14.18,
    speak: 0.0,
    zeta: 0.3571,
    zeta_soft: 0.9798,
    reed_q: 0.1,
    lip_ratio: 0.7477,
    rest_opening: 0.04526,
    steepen: 17.71,
    loss: 0.88,
    apex_ratio: 0.1376,
    seed: 0.5,
    buzz: 0.85,
    voicing_ms: 5.39,
    tongue_ms: 17.24,
    slur_ms: 36.0,
    leap_ms: 60.0,
    dynamics_db: 22.0,
    key_loss: 0.12,
    leap_loss: 0.61,
    octave_loss: 0.5727,
    jitter_cents: 2.0,
    jitter_pressure: 0.008,
    drift_hz: 0.0,
    turbulence_steady: 0.0,
    tune: [-20.3, -20.3, -20.3, -12.5, -12.2, -12.7, -15.4, -15.5, -23.9, -35.7, -35.7, -35.7, -35.7, -35.7],
    accent: -0.6,
    accent_ms: 71.73,
    ..WG_TRUMPET
};

/// Concert oboe (B♭3–G6): narrow conical bore + staple driven by a symmetrical double reed.
pub static WG_OBOE: WgProfile = WgProfile {
    id: "oboe",
    name: "Oboe",
    exciter: Exciter::DoubleReed,
    low_note: 58,
    high_note: 91,
    ref_note: 72.0,
    register_break: 74,
    pressure_soft: 0.40,
    pressure_full: 0.56,
    speak: 0.0,
    breath_curve: 0.7,
    loss: 0.968,
    loss_hz: 5742.7,
    apex_hz: 1064.0,
    apex_damp_hz: 1550.0,
    apex_ratio: 0.16,
    apex_max: 0.5,
    zeta: 1.05,
    zeta_soft: 0.42,
    reed_hz: 10694.7,
    reed_q: 0.742,
    reed_hz_soft: 3068.0,
    reed_q_soft: 2.422,
    vibrato_zeta: -0.08,
    vibrato_pressure: 0.05,
    turbulence: 0.010,
    air: 0.008,
    air_hz: 3200.0,
    tongue_ms: 16.0,
    seed: 0.35,
    voicing_ms: 28.0,
    voicing_drive_exp: 1.4,
    accent: 0.000,
    accent_ms: 75.438,
    tongue_noise: 1.014,
    tongue_noise_ms: 15.0,
    slur_ms: 20.0,
    key_loss: 0.000,
    leap_loss: 0.000,
    octave_loss: 0.203,
    leap_ms: 15.0,
    release_ms: 35.0,
    scoop_cents: 8.0,
    scoop_ms: 25.0,
    jitter_cents: 4.0,
    jitter_pressure: 0.000,
    drift_hz: 0.0,
    turbulence_steady: 0.0,
    tune: [-4.0, -4.0, -4.0, -4.0, -4.0, -4.0, -5.6, -8.0, -2.9, -0.3, 8.5, 24.8, 6.7, 6.7],
    dynamics_db: 15.32,
    tilt_hz_soft: 0.0,
    tilt_hz_full: 12000.0,
    radiation_hz: 2265.4,
    body: [
        Formant { hz: 1316.9, db: 12.50, octaves: 0.453 },
        Formant { hz: 4694.4, db: 10.06, octaves: 1.500 },
        Formant { hz: 1270.4, db: 3.50, octaves: 0.818 },
    ],
    room: 0.22,
    gain: 0.80,
    ..WG_ALTO_SAX
};

/// Bassoon (B♭1–E♭5): 2.55 m narrow conical bore + bocal driven by a symmetrical double reed.
pub static WG_BASSOON: WgProfile = WgProfile {
    id: "bassoon",
    name: "Bassoon",
    exciter: Exciter::DoubleReed,
    low_note: 34,
    high_note: 75,
    ref_note: 53.0,
    register_break: 54,
    pressure_soft: 0.40,
    pressure_full: 0.56,
    speak: 0.0,
    breath_curve: 0.65,
    loss: 0.952,
    loss_hz: 3321.2,
    apex_hz: 470.0,
    apex_damp_hz: 520.0,
    apex_ratio: 0.18,
    apex_max: 0.5,
    zeta: 1.05,
    zeta_soft: 0.42,
    reed_hz: 5218.6,
    reed_q: 0.759,
    reed_hz_soft: 2270.9,
    reed_q_soft: 2.297,
    vibrato_zeta: -0.08,
    vibrato_pressure: 0.05,
    turbulence: 0.010,
    air: 0.009,
    air_hz: 2200.0,
    tongue_ms: 18.0,
    seed: 0.40,
    voicing_ms: 30.0,
    voicing_drive_exp: 1.6,
    accent: 0.017,
    accent_ms: 37.253,
    tongue_noise: 0.791,
    tongue_noise_ms: 18.0,
    slur_ms: 24.9,
    key_loss: 0.047,
    leap_loss: 0.359,
    octave_loss: 0.625,
    leap_ms: 15.0,
    release_ms: 55.0,
    scoop_cents: 10.0,
    scoop_ms: 30.0,
    jitter_cents: 4.0,
    jitter_pressure: 0.008,
    drift_hz: 0.0,
    turbulence_steady: 0.0,
    tune: [-2.9, -2.9, -2.9, -4.7, -7.1, -11.7, -8.0, -2.0, 11.8, 30.5, 30.5, 30.5, 30.5, 30.5],
    dynamics_db: 13.45,
    tilt_hz_soft: 0.0,
    tilt_hz_full: 8000.0,
    radiation_hz: 1623.6,
    body: [
        Formant { hz: 499.6, db: 13.50, octaves: 1.409 },
        Formant { hz: 1637.4, db: -3.05, octaves: 0.656 },
        Formant { hz: 2132.6, db: 3.85, octaves: 1.192 },
    ],
    room: 0.22,
    gain: 1.35,
    ..WG_ALTO_SAX
};

/// Same order as the spectral `PROFILES`.
pub static WG_PROFILES: [&WgProfile; 8] =
    [&WG_TENOR_SAX, &WG_ALTO_SAX, &WG_CLARINET, &WG_FLUTE, &WG_TRUMPET, &WG_FRENCH_HORN, &WG_OBOE, &WG_BASSOON];

// ---- 8 DigiWinds Creative Waveguide Instruments (`dw-*`) ----

/// End-blown Japanese bamboo shakuhachi: open bamboo bore, breathy utaguchi turbulence,
/// bamboo body resonances, and expressive meri/kari breath-pitch inflection.
pub static DW_WG_SHAKUHACHI: WgProfile = WgProfile {
    id: "dw-shakuhachi",
    name: "dw-shakuhachi · Bamboo Flute",
    exciter: Exciter::Jet,
    low_note: 58,
    high_note: 91,
    ref_note: 69.0,
    register_break: 74,
    pressure_soft: 0.28,
    pressure_full: 1.05,
    speak: 0.0,
    breath_curve: 0.88,
    loss: 0.968,
    loss_hz: 6800.0,
    jet_ratio: 0.49,
    jet_offset: 0.62,
    jet_gain: 0.17,
    vibrato_pressure: 0.09,
    turbulence: 0.13,
    air: 1.55,
    air_hz: 3800.0,
    tongue_ms: 6.5,
    accent: 0.10,
    accent_ms: 28.0,
    tongue_noise: 1.35,
    tongue_noise_ms: 26.0,
    slur_ms: 22.0,
    key_loss: 0.08,
    leap_loss: 0.20,
    octave_loss: 0.12,
    leap_ms: 26.0,
    release_ms: 75.0,
    scoop_cents: 22.0,
    scoop_ms: 38.0,
    bend_range: 3.0,
    jitter_cents: 4.5,
    radiation_hz: 2100.0,
    dynamics_db: 11.5,
    tilt_hz_soft: 1250.0,
    tilt_hz_full: 14500.0,
    body: [
        Formant { hz: 540.0, db: 6.5, octaves: 0.72 },
        Formant { hz: 1420.0, db: 5.8, octaves: 0.64 },
        Formant { hz: 2880.0, db: 4.2, octaves: 0.55 },
    ],
    room: 0.32,
    gain: 0.019,
    tune: [-5.6, -5.6, -5.6, -5.6, -5.6, -5.6, -5.0, -4.5, -4.6, -5.5, -7.5, -12.3, -23.8, -23.8],
    breath_pitch_cents: 10.0,
    ..WG_FLUTE
};

/// Closed-end Andean cane siku / panpipe: quarter-wave stopped jet pipe resonating on odd
/// bore harmonics with earthy cane chiff and warm asymmetric overblow glow.
pub static DW_WG_PANPIPE: WgProfile = WgProfile {
    id: "dw-panpipe",
    name: "dw-panpipe · Andean Siku",
    exciter: Exciter::Jet,
    low_note: 55,
    high_note: 91,
    ref_note: 67.0,
    register_break: 0,
    pressure_soft: 0.32,
    pressure_full: 1.02,
    speak: 0.0,
    breath_curve: 0.85,
    loss: 0.966,
    loss_hz: 7200.0,
    jet_ratio: 0.48,
    jet_offset: 0.55,
    jet_gain: 0.19,
    vibrato_pressure: 0.08,
    turbulence: 0.14,
    air: 1.65,
    air_hz: 4200.0,
    tongue_ms: 4.5,
    accent: 0.12,
    accent_ms: 24.0,
    tongue_noise: 1.45,
    tongue_noise_ms: 22.0,
    slur_ms: 14.0,
    key_loss: 0.12,
    leap_loss: 0.24,
    octave_loss: 0.16,
    leap_ms: 20.0,
    release_ms: 65.0,
    scoop_cents: 8.0,
    scoop_ms: 20.0,
    jitter_cents: 3.8,
    radiation_hz: 1950.0,
    dynamics_db: 10.5,
    tilt_hz_soft: 1350.0,
    tilt_hz_full: 13000.0,
    body: [
        Formant { hz: 620.0, db: 7.2, octaves: 0.68 },
        Formant { hz: 1850.0, db: 5.0, octaves: 0.65 },
        Formant { hz: 3600.0, db: 3.2, octaves: 0.60 },
    ],
    room: 0.32,
    gain: 0.021,
    tune: [-11.9, -11.9, -11.9, -11.9, -11.9, -11.9, -10.8, -9.8, -9.9, -11.2, -15.0, -24.3, -45.1, -45.1],
    stopped_pipe: true,
    breath_pitch_cents: 6.0,
    ..WG_FLUTE
};

/// Deep cylindrical Grenadilla bass clarinet (B♭1–F5): velvety woody chalumeau odd harmonics
/// at pp that bark with resonant authority at ff.
pub static DW_WG_BASS_CLARINET: WgProfile = WgProfile {
    id: "dw-bass-clarinet",
    name: "dw-bass-clarinet · Deep Chalumeau",
    exciter: Exciter::Reed,
    low_note: 34,
    high_note: 77,
    ref_note: 48.0,
    register_break: 57,
    pressure_soft: 0.355,
    pressure_full: 0.835,
    speak: 0.0,
    breath_curve: 0.78,
    loss: 0.966,
    loss_hz: 920.0,
    zeta: 0.36,
    zeta_soft: 0.88,
    reed_hz: 1680.0,
    reed_q: 0.48,
    reed_hz_soft: 1450.0,
    reed_q_soft: 0.95,
    vibrato_zeta: -0.12,
    turbulence: 0.024,
    air: 0.011,
    air_hz: 2100.0,
    tongue_ms: 7.5,
    voicing_ms: 34.0,
    voicing_drive_exp: 2.6,
    accent: 0.06,
    accent_ms: 45.0,
    slur_ms: 14.0,
    key_loss: 0.14,
    leap_loss: 0.42,
    octave_loss: 0.22,
    leap_ms: 18.0,
    release_ms: 58.0,
    scoop_cents: 8.0,
    scoop_ms: 26.0,
    dynamics_db: 9.5,
    tilt_hz_soft: 680.0,
    tilt_hz_full: 8800.0,
    radiation_hz: 980.0,
    body: [
        Formant { hz: 180.0, db: 12.2, octaves: 0.88 },
        Formant { hz: 920.0, db: 6.4, octaves: 0.82 },
        Formant { hz: 2450.0, db: 4.8, octaves: 0.95 },
    ],
    room: 0.26,
    gain: 1.15,
    tune: [-4.1, -4.1, -4.1, -5.8, -8.0, -10.3, -11.6, -10.8, -11.7, -34.4, -34.4, -34.4, -34.4, -34.4],
    ..WG_CLARINET
};

/// Lyrical curved B♭ soprano saxophone: short conical brass bore with golden vocal midrange.
pub static DW_WG_SOPRANO_SAX: WgProfile = WgProfile {
    id: "dw-soprano-sax",
    name: "dw-soprano-sax · Curved Soprano",
    exciter: Exciter::Reed,
    low_note: 56,
    high_note: 88,
    ref_note: 67.0,
    register_break: 72,
    loss_hz: 4100.0,
    apex_hz: 980.0,
    apex_damp_hz: 1380.0,
    reed_hz: 9400.0,
    reed_hz_soft: 3100.0,
    reed_q_soft: 2.1,
    vibrato_zeta: -0.16,
    slur_ms: 14.0,
    key_loss: 0.28,
    leap_loss: 0.58,
    octave_loss: 0.06,
    scoop_cents: 20.0,
    scoop_ms: 34.0,
    radiation_hz: 1780.0,
    tilt_hz_soft: 1400.0,
    tilt_hz_full: 11500.0,
    body: [
        Formant { hz: 640.0, db: 6.8, octaves: 0.68 },
        Formant { hz: 1380.0, db: 7.5, octaves: 0.58 },
        Formant { hz: 3150.0, db: 5.5, octaves: 0.72 },
    ],
    room: 0.25,
    gain: 1.35,
    tune: [-2.5, -2.5, -2.5, -2.5, -2.5, -2.5, -3.7, -5.0, 0.3, 5.8, 15.8, 3.6, 3.6, 3.6],
    ..WG_ALTO_SAX
};

/// Pastoral F English horn (cor anglais): narrow conical double reed with pear-shaped bell cavity.
pub static DW_WG_ENGLISH_HORN: WgProfile = WgProfile {
    id: "dw-english-horn",
    name: "dw-english-horn · Cor Anglais",
    exciter: Exciter::DoubleReed,
    low_note: 52,
    high_note: 81,
    ref_note: 65.0,
    register_break: 67,
    loss_hz: 4400.0,
    apex_hz: 760.0,
    apex_damp_hz: 1120.0,
    reed_hz: 7800.0,
    reed_hz_soft: 2600.0,
    reed_q_soft: 2.35,
    slur_ms: 22.0,
    key_loss: 0.02,
    leap_loss: 0.14,
    octave_loss: 0.22,
    scoop_cents: 12.0,
    scoop_ms: 30.0,
    radiation_hz: 1750.0,
    tilt_hz_soft: 1100.0,
    tilt_hz_full: 10500.0,
    body: [
        Formant { hz: 940.0, db: 13.8, octaves: 0.42 },
        Formant { hz: 1240.0, db: 5.8, octaves: 0.65 },
        Formant { hz: 2950.0, db: 5.2, octaves: 0.85 },
    ],
    room: 0.28,
    gain: 1.35,
    tune: [-4.1, -4.1, -4.1, -4.1, -4.1, -5.4, -7.9, -3.7, -1.6, 5.9, 21.5, 21.5, 21.5, 21.5],
    ..WG_OBOE
};

/// The lips and tube the two creative brasses are voiced on. They differ from [`WG_TRUMPET`], which
/// is tuned to stay on its notes.
const DW_BRASS: WgProfile = WgProfile {
    id: "trumpet",
    name: "Trumpet",
    exciter: Exciter::Lips,
    low_note: 52,
    high_note: 84,
    ref_note: 67.0,
    register_break: 0,
    pressure_soft: 3.5,
    pressure_full: 10.0,
    speak: 0.0,
    breath_curve: 1.0,
    loss: 0.97,
    loss_hz: 5500.0,
    apex_hz: 6000.0,
    pedal_note: 46.0,
    max_partial: 10,
    lip_ratio: 0.83,
    valve_ms: 3.0,
    vibrato_zeta: 0.0,
    vibrato_pressure: 0.0,
    turbulence: 0.002,
    air: 0.0018,
    air_hz: 3000.0,
    tongue_ms: 14.0,
    accent: 0.000,
    accent_ms: 24.717,
    voicing_ms: 14.0,
    tongue_noise: 1.538,
    tongue_noise_ms: 15.0,
    slur_ms: 22.8,
    release_ms: 35.0,
    scoop_cents: 12.0,
    scoop_ms: 20.0,
    jitter_cents: 2.0,
    jitter_pressure: 0.008,
    drift_hz: 0.0,
    turbulence_steady: 0.0,
    radiation_hz: 2983.6,
    room: 0.22,
    apex_ratio: 0.16,
    zeta: 0.30,
    reed_q: 0.37,
    rest_opening: 0.03,
    valve_stiffness: 3.15,
    dynamics_db: 6.68,
    gain: 0.42,
    tune: [-49.8, -49.8, -49.8, -49.8, -49.8, -49.7, -38.4, -34.0, -42.7, -80.8, -148.0, -105.0, -105.0, -105.0],
    seed: 0.45,
    buzz: 0.3,
    steepen: 12.5,
    tilt_hz_soft: 854.8,
    tilt_hz_full: 19995.3,
    body: [
        Formant { hz: 215.2, db: -11.99, octaves: 1.500 },
        Formant { hz: 1750.8, db: 13.21, octaves: 1.499 },
        Formant { hz: 1128.1, db: 14.78, octaves: 1.483 },
    ],
    cup_hz: 800.0,
    cup_z: 2.8,
    cup_r: 0.55,
    key_loss: 0.609,
    leap_loss: 0.922,
    octave_loss: 0.000,
    leap_ms: 50.0,
    voicing_drive_exp: 0.0,
    ..WG_CLARINET
};

/// Velvet slide flugelbone: deep conical cup + gentle brass steepening on a continuous slide bore.
pub static DW_WG_SLIDE_FLUGEL: WgProfile = WgProfile {
    id: "dw-slide-flugel",
    name: "dw-slide-flugel · Slide Flugelbone",
    exciter: Exciter::Lips,
    low_note: 44,
    high_note: 76,
    ref_note: 58.0,
    pedal_note: 40.0,
    max_partial: 10,
    loss_hz: 4200.0,
    apex_hz: 4600.0,
    cup_hz: 620.0,
    cup_z: 2.5,
    cup_r: 0.58,
    seed: 0.65,
    buzz: 0.5,
    steepen: 7.5,
    slur_ms: 24.0,
    key_loss: 0.10,
    leap_loss: 0.25,
    octave_loss: 0.05,
    scoop_cents: 18.0,
    scoop_ms: 28.0,
    tune: [-50.0, -50.0, -50.0, -50.0, -50.0, -34.3, -28.3, -37.1, -61.8, -104.3, -104.3, -104.3, -104.3, -104.3],
    radiation_hz: 1650.0,
    dynamics_db: 9.5,
    tilt_hz_soft: 680.0,
    tilt_hz_full: 14000.0,
    body: [
        Formant { hz: 360.0, db: 8.5, octaves: 0.85 },
        Formant { hz: 920.0, db: 10.5, octaves: 0.95 },
        Formant { hz: 2150.0, db: 4.5, octaves: 0.80 },
    ],
    room: 0.28,
    gain: 0.34,
    continuous_slide: true,
    ..DW_BRASS
};

/// Stem-out wah mute jazz brass: shock-steepened lip waveguide radiating through a high-pass
/// metallic mute cavity.
pub static DW_WG_MUTED_BRASS: WgProfile = WgProfile {
    id: "dw-muted-brass",
    name: "dw-muted-brass · Muted Jazz Brass",
    exciter: Exciter::Lips,
    low_note: 52,
    high_note: 82,
    ref_note: 67.0,
    pressure_full: 8.5,
    speak: 0.0,
    steepen: 11.5,
    turbulence: 0.002,
    air: 0.0035,
    air_hz: 3800.0,
    radiation_hz: 2450.0,
    dynamics_db: 8.5,
    tilt_hz_soft: 1450.0,
    tilt_hz_full: 19500.0,
    body: [
        Formant { hz: 320.0, db: -8.0, octaves: 1.40 },
        Formant { hz: 2050.0, db: 10.5, octaves: 0.45 },
        Formant { hz: 3750.0, db: 10.5, octaves: 0.50 },
    ],
    room: 0.24,
    gain: 1.15,
    ..DW_BRASS
};

/// Physical-model bowed viola da gamba: two-segment nut/bridge string waveguide with passive
/// hyperbolic rosin slip-stick friction and carved spruce/maple viol body resonances.
pub static DW_WG_BOWED_VIOLA: WgProfile = WgProfile {
    id: "dw-bowed-viola",
    name: "dw-bowed-viola · Viola da Gamba",
    exciter: Exciter::Bowed,
    low_note: 38,
    high_note: 78,
    ref_note: 57.0,
    register_break: 0,
    pressure_soft: 0.14,
    pressure_full: 0.52,
    speak: 0.0,
    breath_curve: 0.75,
    loss: 0.992,
    loss_hz: 5800.0,
    zeta: 0.92,
    zeta_soft: 0.72,
    vibrato_zeta: 0.08,
    vibrato_pressure: 0.06,
    turbulence: 0.015,
    air: 0.006,
    air_hz: 3400.0,
    tongue_ms: 8.0,
    seed: 0.35,
    voicing_ms: 14.0,
    voicing_drive_exp: 1.0,
    accent: 0.18,
    accent_ms: 42.0,
    tongue_noise: 0.55,
    tongue_noise_ms: 18.0,
    slur_ms: 18.0,
    key_loss: 0.03,
    leap_loss: 0.08,
    octave_loss: 0.05,
    leap_ms: 16.0,
    release_ms: 95.0,
    scoop_cents: 10.0,
    scoop_ms: 28.0,
    bend_range: 2.0,
    jitter_cents: 2.8,
    jitter_pressure: 0.006,
    drift_hz: 0.0,
    turbulence_steady: 0.0,
    tune: [-0.1, -0.1, -0.1, 0.0, 0.0, -0.3, -0.3, -0.7, -1.2, -1.4, 0.1, 0.1, 0.1, 0.1],
    dynamics_db: 8.5,
    tilt_hz_soft: 1100.0,
    tilt_hz_full: 13500.0,
    radiation_hz: 260.0,
    body: [
        Formant { hz: 245.0, db: 11.2, octaves: 0.55 },
        Formant { hz: 580.0, db: 7.8, octaves: 0.65 },
        Formant { hz: 2180.0, db: 6.4, octaves: 0.62 },
    ],
    room: 0.30,
    gain: 0.18,
    bow_position: 0.135,
    ..WG_CLARINET
};

pub static DW_WG_PROFILES: [&WgProfile; 8] = [
    &DW_WG_SHAKUHACHI,
    &DW_WG_PANPIPE,
    &DW_WG_BASS_CLARINET,
    &DW_WG_SOPRANO_SAX,
    &DW_WG_ENGLISH_HORN,
    &DW_WG_SLIDE_FLUGEL,
    &DW_WG_MUTED_BRASS,
    &DW_WG_BOWED_VIOLA,
];

pub fn all_wg_profiles() -> impl Iterator<Item = &'static WgProfile> {
    WG_PROFILES.iter().chain(DW_WG_PROFILES.iter()).copied()
}

/// Exact id, or the family of a variant (`tenor-sax-classic` plays `tenor-sax`).
pub fn wg_profile_by_id(id: &str) -> Option<&'static WgProfile> {
    all_wg_profiles()
        .find(|p| p.id == id)
        .or_else(|| WG_PROFILES.iter().copied().find(|p| id.strip_suffix("-classic") == Some(p.id)))
}
