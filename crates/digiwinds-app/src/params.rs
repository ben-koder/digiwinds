//! The typed parameter definitions of every model: the one list behind validation, editor
//! descriptors and what the lab may fit.

use digiwinds_core::instrument::synth::{Filter, Kind, Layer, LfoShape, Route, Source, Target};
use digiwinds_core::instrument::{HybridProfile, Profile, SynthProfile, WgProfile};
use digiwinds_core::synth::{SynthExt, Vowel};
use digiwinds_core::EwiPatch;

/// Parameters a document may leave out. It then gets the default, which leaves the feature off
/// (`buzz`: without it lips would not speak; other exciters ignore it; `lock`: off; `even_low_db`,
/// `even_high_db`: no change; `vent`: no register hole; `drift_hz`: no limit; `speak`: the same
/// pressure and embouchure for every note; `double_rate`: off; `blend`: all copies alike;
/// `even_second`: all even harmonics; `turbulence_steady`: the valve chops all of it).
pub fn optional(key: &str) -> bool {
    matches!(
        key,
        "buzz"
            | "lock"
            | "blend"
            | "even_low_db"
            | "even_high_db"
            | "vent"
            | "drift_hz"
            | "speak"
            | "double_rate"
            | "even_second"
            | "turbulence_steady"
    ) || key.starts_with("trim_")
}

pub struct ParamDesc<T: 'static = Profile> {
    /// Stable key in documents.
    pub key: &'static str,
    pub unit: &'static str,
    pub min: f32,
    pub max: f32,
    /// Value a fresh sound starts from.
    pub default: f32,
    /// Perceived and edited logarithmically.
    pub log: bool,
    /// The lab may fit it to recordings (articulation and room are set by ear).
    pub fit: bool,
    /// Only has an effect when this other parameter is non-zero.
    pub applies_with: Option<&'static str>,
    /// Names of the values 0, 1, 2 … of a choice, which is what a document holds; else empty.
    pub choices: &'static [&'static str],
    pub get: fn(&T) -> f32,
    /// A whole-number or on/off field keeps the nearest value it can hold, so `get` afterwards
    /// differs from what was set if that was not one.
    pub set: fn(&mut T, f32),
}

impl<T> std::fmt::Debug for ParamDesc<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} [{}..{}] {}", self.key, self.min, self.max, self.unit)
    }
}

/// How a field of each type is read and written as a number.
trait Scalar: Copy {
    fn load(self) -> f32;
    fn store(value: f32) -> Self;
}

impl Scalar for f32 {
    fn load(self) -> f32 {
        self
    }
    fn store(value: f32) -> Self {
        value
    }
}

impl Scalar for u8 {
    fn load(self) -> f32 {
        f32::from(self)
    }
    fn store(value: f32) -> Self {
        value as u8
    }
}

impl Scalar for bool {
    fn load(self) -> f32 {
        f32::from(u8::from(self))
    }
    fn store(value: f32) -> Self {
        value != 0.0
    }
}

impl Scalar for Vowel {
    fn load(self) -> f32 {
        match self {
            Vowel::U => 0.0,
            Vowel::O => 1.0,
            Vowel::A => 2.0,
            Vowel::E => 3.0,
            Vowel::I => 4.0,
        }
    }
    fn store(value: f32) -> Self {
        match value as u8 {
            0 => Vowel::U,
            1 => Vowel::O,
            2 => Vowel::A,
            3 => Vowel::E,
            _ => Vowel::I,
        }
    }
}

macro_rules! scalar_choices {
    ($($choice:ty),+) => {
        $(impl Scalar for $choice {
            fn load(self) -> f32 {
                self.index() as f32
            }
            fn store(value: f32) -> Self {
                Self::from_index(value as usize)
            }
        })+
    };
}

scalar_choices!(Kind, Filter, LfoShape, Source, Target);

macro_rules! params {
    (@choices) => { &[] };
    (@choices $choices:expr) => { $choices };
    ($(#[$doc:meta])* $table:ident: $owner:ty; $($key:ident ($($field:tt)+) : $unit:literal, $min:expr, $max:expr, $default:expr, $log:literal, $fit:literal, $with:expr $(, $choices:expr)?;)+) => {
        $(#[$doc])*
        pub static $table: &[ParamDesc<$owner>] = &[$(ParamDesc {
            key: stringify!($key),
            unit: $unit,
            min: $min,
            max: $max,
            default: $default,
            log: $log,
            fit: $fit,
            applies_with: $with,
            choices: params!(@choices $($choices)?),
            get: |p| Scalar::load(p.$($field)+),
            set: |p, v| p.$($field)+ = Scalar::store(v),
        }),+];
    };
}

params! {
    /// Every parameter of the spectral model, in canonical order. All edits replace the voice.
    SPECTRAL_PARAMS: Profile;
    ref_note(ref_note): "note", 0.0, 127.0, 60.0, false, false, None;
    slope(slope): "", -2.0, 6.0, 1.0, false, true, None;
    even_db(even_db): "dB", -60.0, 24.0, 0.0, false, true, None;
    even_db_upper(even_db_upper): "dB", -60.0, 24.0, 0.0, false, true, None;
    formant1_hz(formants[0].hz): "Hz", 20.0, 16000.0, 500.0, true, true, Some("formant1_db");
    formant1_db(formants[0].db): "dB", -40.0, 40.0, 0.0, false, true, None;
    formant1_octaves(formants[0].octaves): "oct", 0.02, 6.0, 1.0, false, true, Some("formant1_db");
    formant2_hz(formants[1].hz): "Hz", 20.0, 16000.0, 1500.0, true, true, Some("formant2_db");
    formant2_db(formants[1].db): "dB", -40.0, 40.0, 0.0, false, true, None;
    formant2_octaves(formants[1].octaves): "oct", 0.02, 6.0, 1.0, false, true, Some("formant2_db");
    formant3_hz(formants[2].hz): "Hz", 20.0, 16000.0, 3000.0, true, true, Some("formant3_db");
    formant3_db(formants[2].db): "dB", -40.0, 40.0, 0.0, false, true, None;
    formant3_octaves(formants[2].octaves): "oct", 0.02, 6.0, 1.0, false, true, Some("formant3_db");
    cutoff_hz(cutoff_hz): "Hz", 50.0, 20000.0, 3000.0, true, true, None;
    cutoff_track(cutoff_track): "", -1.0, 2.0, 0.3, false, true, None;
    rolloff_db_oct(rolloff_db_oct): "dB/oct", 0.0, 60.0, 9.0, false, true, None;
    highpass_hz(highpass_hz): "Hz", 0.0, 8000.0, 0.0, false, true, None;
    breath_curve(breath_curve): "", 0.05, 8.0, 0.8, false, true, None;
    loudness_exp(loudness_exp): "", 0.05, 8.0, 1.5, false, true, None;
    soft_brightness(soft_brightness): "", 0.0, 1.0, 0.2, false, true, None;
    kappa(kappa): "", 0.0, 8.0, 0.7, false, true, None;
    brass_threshold(brass_threshold): "", 0.0, 2.0, 0.8, false, true, Some("brass_amount");
    brass_amount(brass_amount): "", 0.0, 4.0, 0.0, false, true, None;
    bite_brightness(bite_brightness): "", -2.0, 2.0, 0.1, false, false, None;
    vibrato_level_db(vibrato_level_db): "dB", -40.0, 40.0, 0.0, false, true, None;
    vibrato_bright(vibrato_bright): "", -2.0, 2.0, 0.0, false, true, None;
    blip(blip): "", 0.0, 2.0, 0.0, false, false, None;
    noise_level(noise_level): "", 0.0, 4.0, 0.02, false, true, None;
    noise_breath_exp(noise_breath_exp): "", 0.0, 8.0, 1.5, false, true, None;
    noise_pitch_exp(noise_pitch_exp): "", -4.0, 4.0, 0.0, false, true, None;
    noise_hz(noise_hz): "Hz", 20.0, 20000.0, 2000.0, true, true, None;
    noise_q(noise_q): "", 0.05, 30.0, 1.0, true, true, None;
    noise_track(noise_track): "", -1.0, 2.0, 0.3, false, true, None;
    noise_harmonic(noise_harmonic): "", 0.0, 1.0, 0.3, false, true, None;
    attack_ms(attack_ms): "ms", 0.5, 1000.0, 20.0, true, false, None;
    attack_pitch_exp(attack_pitch_exp): "", -2.0, 3.0, 0.5, false, false, None;
    attack_drive_exp(attack_drive_exp): "", 0.0, 4.0, 0.5, false, false, None;
    accent_db(accent_db): "dB", -24.0, 24.0, 2.0, false, false, None;
    accent_ms(accent_ms): "ms", 0.0, 2000.0, 60.0, false, false, Some("accent_db");
    tongue_speed(tongue_speed): "", 0.0, 20.0, 1.0, false, false, None;
    accent_soft(accent_soft): "", 0.0, 1.0, 0.0, false, false, Some("accent_db");
    tongue_breath_exp(tongue_breath_exp): "", 0.0, 8.0, 2.0, false, false, Some("tongue_noise");
    tongue_noise(tongue_noise): "", 0.0, 4.0, 0.0, false, false, None;
    tongue_ms(tongue_ms): "ms", 0.0, 1000.0, 10.0, false, false, Some("tongue_noise");
    scoop_cents(scoop_cents): "cents", -600.0, 600.0, 0.0, false, false, None;
    scoop_ms(scoop_ms): "ms", 0.0, 1000.0, 30.0, false, false, Some("scoop_cents");
    chiff(chiff): "", 0.0, 8.0, 0.0, false, false, None;
    slur_ms(slur_ms): "ms", 0.1, 500.0, 12.0, true, false, None;
    slur_dip(slur_dip): "", 0.0, 1.0, 0.1, false, false, None;
    leap_dip(leap_dip): "", -1.0, 1.0, 0.2, false, false, None;
    octave_dip(octave_dip): "", -1.0, 1.0, 0.1, false, false, None;
    octave_seed(octave_seed): "", 0.001, 1.0, 0.3, false, false, None;
    slur_noise(slur_noise): "", 0.0, 4.0, 0.0, false, false, None;
    release_ms(release_ms): "ms", 0.5, 10000.0, 60.0, true, false, None;
    breath_pitch_cents(breath_pitch_cents): "cents", -200.0, 200.0, 0.0, false, true, None;
    bend_range(bend_range): "semitones", 0.0, 24.0, 2.0, false, false, None;
    jitter_cents(jitter_cents): "cents", 0.0, 100.0, 3.0, false, true, None;
    jitter_db(jitter_db): "dB", 0.0, 12.0, 0.3, false, true, None;
    room(room): "", 0.0, 1.0, 0.1, false, false, None;
    gain(gain): "", 0.0, 8.0, 1.0, false, false, None;
    formant_breath_oct(formant_breath_oct): "oct", -4.0, 4.0, 0.0, false, false, None;
    sub_level(sub_level): "", 0.0, 4.0, 0.0, false, false, None;
    shimmer_depth(shimmer_depth): "", 0.0, 1.0, 0.0, false, false, None;
    shimmer_hz(shimmer_hz): "Hz", 0.0, 50.0, 0.0, false, false, Some("shimmer_depth");
    stereo_width(stereo_width): "", 0.0, 1.0, 0.0, false, false, None;
    bell_chiff(bell_chiff): "", 0.0, 8.0, 0.0, false, false, None;
    bell_decay_ms(bell_decay_ms): "ms", 0.0, 4000.0, 0.0, false, false, Some("bell_chiff");
    leap_glide_ms(leap_glide_ms): "ms", 0.0, 2000.0, 0.0, false, false, None;
    register_break(register_break): "note", 0.0, 127.0, 0.0, false, false, None;
}

params! {
    /// Every number of the waveguide model; the exciter is part of the model tag.
    WAVEGUIDE_PARAMS: WgProfile;
    low_note(low_note): "", 0.0, 127.0, 48.0, false, false, None;
    high_note(high_note): "", 0.0, 127.0, 96.0, false, false, None;
    ref_note(ref_note): "", 0.0, 127.0, 60.0, false, false, None;
    register_break(register_break): "", 0.0, 127.0, 0.0, false, false, None;
    pressure_soft(pressure_soft): "", 0.0, 20.0, 0.4, false, false, None;
    pressure_full(pressure_full): "", 0.0, 20.0, 0.8, false, false, None;
    speak(speak): "", 0.0, 0.5, 0.0, false, false, None;
    breath_curve(breath_curve): "", 0.05, 8.0, 1.0, false, false, None;
    loss(loss): "", 0.0, 0.999, 0.9, false, false, None;
    loss_hz(loss_hz): "Hz", 20.0, 20000.0, 1500.0, true, false, None;
    apex_hz(apex_hz): "Hz", 0.0, 20000.0, 0.0, false, false, None;
    apex_damp_hz(apex_damp_hz): "Hz", 0.0, 20000.0, 0.0, false, false, None;
    apex_ratio(apex_ratio): "", 0.0, 1.0, 0.0, false, false, None;
    apex_max(apex_max): "", 0.0, 1.0, 0.35, false, false, None;
    zeta(zeta): "", 0.0, 4.0, 0.3, false, false, None;
    zeta_soft(zeta_soft): "", 0.0, 4.0, 1.0, false, false, None;
    reed_hz(reed_hz): "Hz", 20.0, 20000.0, 2500.0, true, false, None;
    reed_q(reed_q): "", 0.01, 4.0, 0.5, false, false, None;
    reed_hz_soft(reed_hz_soft): "Hz", 0.0, 20000.0, 0.0, false, false, None;
    reed_q_soft(reed_q_soft): "", 0.0, 4.0, 0.0, false, false, None;
    jet_ratio(jet_ratio): "", 0.0, 2.0, 0.5, false, false, None;
    jet_offset(jet_offset): "", -2.0, 2.0, 0.0, false, false, None;
    jet_gain(jet_gain): "", 0.0, 8.0, 1.0, false, false, None;
    pedal_note(pedal_note): "note", 0.0, 127.0, 46.0, false, false, None;
    max_partial(max_partial): "", 0.0, 32.0, 8.0, false, false, None;
    lip_ratio(lip_ratio): "", 0.25, 4.0, 1.0, false, false, None;
    rest_opening(rest_opening): "", -2.0, 4.0, 1.0, false, false, None;
    valve_stiffness(valve_stiffness): "", 0.0, 16.0, 0.0, false, false, None;
    valve_ms(valve_ms): "ms", 0.0, 100.0, 1.0, false, false, None;
    cup_hz(cup_hz): "Hz", 0.0, 8000.0, 0.0, false, false, None;
    cup_z(cup_z): "", 0.0, 20.0, 0.0, false, false, None;
    cup_r(cup_r): "", 0.0, 20.0, 0.0, false, false, None;
    steepen(steepen): "samples", 0.0, 64.0, 0.0, false, false, None;
    vibrato_zeta(vibrato_zeta): "", -2.0, 2.0, 0.0, false, false, None;
    vibrato_pressure(vibrato_pressure): "", -2.0, 2.0, 0.0, false, false, None;
    turbulence(turbulence): "", 0.0, 2.0, 0.02, false, false, None;
    turbulence_steady(turbulence_steady): "", 0.0, 1.0, 0.0, false, false, Some("turbulence");
    air(air): "", 0.0, 2.0, 0.01, false, false, None;
    air_hz(air_hz): "Hz", 20.0, 20000.0, 3000.0, true, false, None;
    tongue_ms(tongue_ms): "ms", 0.0, 1000.0, 10.0, false, false, None;
    accent(accent): "", -2.0, 4.0, 0.0, false, false, None;
    accent_ms(accent_ms): "ms", 0.0, 2000.0, 40.0, false, false, None;
    seed(seed): "", 0.0, 4.0, 0.0, false, false, None;
    buzz(buzz): "", 0.0, 4.0, 0.8, false, false, None;
    voicing_ms(voicing_ms): "ms", 0.0, 1000.0, 0.0, false, false, None;
    voicing_drive_exp(voicing_drive_exp): "", 0.0, 4.0, 0.0, false, false, None;
    tongue_noise(tongue_noise): "", 0.0, 4.0, 0.0, false, false, None;
    tongue_noise_ms(tongue_noise_ms): "ms", 0.0, 1000.0, 10.0, false, false, None;
    slur_ms(slur_ms): "ms", 0.1, 500.0, 10.0, true, false, None;
    key_loss(key_loss): "", 0.0, 1.0, 0.0, false, false, None;
    leap_loss(leap_loss): "", 0.0, 1.0, 0.0, false, false, None;
    octave_loss(octave_loss): "", 0.0, 1.0, 0.0, false, false, None;
    leap_ms(leap_ms): "ms", 0.0, 500.0, 10.0, false, false, None;
    release_ms(release_ms): "ms", 0.5, 10000.0, 60.0, true, false, None;
    scoop_cents(scoop_cents): "cents", -600.0, 600.0, 0.0, false, false, None;
    scoop_ms(scoop_ms): "ms", 0.0, 1000.0, 30.0, false, false, None;
    bend_range(bend_range): "semitones", 0.0, 24.0, 2.0, false, false, None;
    jitter_cents(jitter_cents): "cents", 0.0, 100.0, 2.0, false, false, None;
    jitter_pressure(jitter_pressure): "", 0.0, 1.0, 0.0, false, false, None;
    dynamics_db(dynamics_db): "dB", -60.0, 60.0, 0.0, false, false, None;
    tilt_hz_soft(tilt_hz_soft): "Hz", 0.0, 20000.0, 0.0, false, false, None;
    tilt_hz_full(tilt_hz_full): "Hz", 0.0, 20000.0, 0.0, false, false, None;
    even_low_db(even_low_db): "dB", -60.0, 24.0, 0.0, false, false, None;
    even_high_db(even_high_db): "dB", -60.0, 24.0, 0.0, false, false, None;
    even_second(even_second): "", 0.0, 1.0, 0.0, false, false, None;
    vent(vent): "", 0.0, 0.8, 0.0, false, false, None;
    drift_hz(drift_hz): "Hz", 0.0, 100.0, 0.0, false, false, None;
    radiation_hz(radiation_hz): "Hz", 0.0, 8000.0, 200.0, false, false, None;
    room(room): "", 0.0, 1.0, 0.1, false, false, None;
    gain(gain): "", 0.0, 8.0, 1.0, false, false, None;
    stopped_pipe(stopped_pipe): "", 0.0, 1.0, 0.0, false, false, None;
    continuous_slide(continuous_slide): "", 0.0, 1.0, 0.0, false, false, None;
    double_rate(double_rate): "", 0.0, 1.0, 0.0, false, false, None;
    breath_pitch_cents(breath_pitch_cents): "cents", -200.0, 200.0, 0.0, false, false, None;
    bow_position(bow_position): "", 0.05, 0.3, 0.12, false, false, None;
    body1_hz(body[0].hz): "Hz", 20.0, 20000.0, 500.0, true, false, Some("body1_db");
    body1_db(body[0].db): "dB", -40.0, 40.0, 0.0, false, false, None;
    body1_octaves(body[0].octaves): "oct", 0.02, 6.0, 1.0, false, false, Some("body1_db");
    body2_hz(body[1].hz): "Hz", 20.0, 20000.0, 1000.0, true, false, Some("body2_db");
    body2_db(body[1].db): "dB", -40.0, 40.0, 0.0, false, false, None;
    body2_octaves(body[1].octaves): "oct", 0.02, 6.0, 1.0, false, false, Some("body2_db");
    body3_hz(body[2].hz): "Hz", 20.0, 20000.0, 1500.0, true, false, Some("body3_db");
    body3_db(body[2].db): "dB", -40.0, 40.0, 0.0, false, false, None;
    body3_octaves(body[2].octaves): "oct", 0.02, 6.0, 1.0, false, false, Some("body3_db");
    tune_24(tune[0]): "cents", -600.0, 600.0, 0.0, false, false, None;
    tune_30(tune[1]): "cents", -600.0, 600.0, 0.0, false, false, None;
    tune_36(tune[2]): "cents", -600.0, 600.0, 0.0, false, false, None;
    tune_42(tune[3]): "cents", -600.0, 600.0, 0.0, false, false, None;
    tune_48(tune[4]): "cents", -600.0, 600.0, 0.0, false, false, None;
    tune_54(tune[5]): "cents", -600.0, 600.0, 0.0, false, false, None;
    tune_60(tune[6]): "cents", -600.0, 600.0, 0.0, false, false, None;
    tune_66(tune[7]): "cents", -600.0, 600.0, 0.0, false, false, None;
    tune_72(tune[8]): "cents", -600.0, 600.0, 0.0, false, false, None;
    tune_78(tune[9]): "cents", -600.0, 600.0, 0.0, false, false, None;
    tune_84(tune[10]): "cents", -600.0, 600.0, 0.0, false, false, None;
    tune_90(tune[11]): "cents", -600.0, 600.0, 0.0, false, false, None;
    tune_96(tune[12]): "cents", -600.0, 600.0, 0.0, false, false, None;
    tune_102(tune[13]): "cents", -600.0, 600.0, 0.0, false, false, None;
    trim_24(trim[0]): "dB", -40.0, 40.0, 0.0, false, false, None;
    trim_30(trim[1]): "dB", -40.0, 40.0, 0.0, false, false, None;
    trim_36(trim[2]): "dB", -40.0, 40.0, 0.0, false, false, None;
    trim_42(trim[3]): "dB", -40.0, 40.0, 0.0, false, false, None;
    trim_48(trim[4]): "dB", -40.0, 40.0, 0.0, false, false, None;
    trim_54(trim[5]): "dB", -40.0, 40.0, 0.0, false, false, None;
    trim_60(trim[6]): "dB", -40.0, 40.0, 0.0, false, false, None;
    trim_66(trim[7]): "dB", -40.0, 40.0, 0.0, false, false, None;
    trim_72(trim[8]): "dB", -40.0, 40.0, 0.0, false, false, None;
    trim_78(trim[9]): "dB", -40.0, 40.0, 0.0, false, false, None;
    trim_84(trim[10]): "dB", -40.0, 40.0, 0.0, false, false, None;
    trim_90(trim[11]): "dB", -40.0, 40.0, 0.0, false, false, None;
    trim_96(trim[12]): "dB", -40.0, 40.0, 0.0, false, false, None;
    trim_102(trim[13]): "dB", -40.0, 40.0, 0.0, false, false, None;
}

params! {
    /// The hybrid's own numbers; its two branches use the waveguide and spectral tables.
    HYBRID_PARAMS: HybridProfile;
    wg_mix_soft(wg_mix_soft): "", 0.0, 1.0, 0.3, false, false, None;
    wg_mix_full(wg_mix_full): "", 0.0, 1.0, 0.6, false, false, None;
    lock(lock): "", 0.0, 1.0, 0.0, false, false, None;
    transient_wg_boost(transient_wg_boost): "", 0.0, 1.0, 0.2, false, false, None;
    transient_ms(transient_ms): "ms", 0.0, 2000.0, 60.0, false, false, None;
    subtone_air(subtone_air): "", 0.0, 4.0, 0.0, false, false, None;
    subtone_hz(subtone_hz): "Hz", 20.0, 20000.0, 1500.0, false, false, None;
    subtone_q(subtone_q): "", 0.05, 30.0, 1.0, false, false, None;
    subtone_track(subtone_track): "", -1.0, 2.0, 0.3, false, false, None;
    bark_threshold(bark_threshold): "", 0.0, 1.0, 0.6, false, false, None;
    bark_drive(bark_drive): "", 0.0, 16.0, 1.0, false, false, None;
    bark_asym(bark_asym): "", -2.0, 2.0, 0.0, false, false, None;
    bark_mix(bark_mix): "", 0.0, 1.0, 0.0, false, false, None;
    bark_tone_hz(bark_tone_hz): "Hz", 20.0, 20000.0, 2000.0, false, false, None;
    growl_bite(growl_bite): "", 0.0, 4.0, 0.0, false, false, None;
    growl_hz(growl_hz): "Hz", 0.0, 500.0, 80.0, false, false, None;
    room(room): "", 0.0, 1.0, 0.1, false, false, None;
    gain(gain): "", 0.0, 8.0, 1.0, false, false, None;
}

params! {
    /// The extensions of the EWI emulation beyond the hardware patch.
    EXT_PARAMS: SynthExt;
    legato_glide_ms(legato_glide_ms): "ms", 0.0, 2000.0, 0.0, false, false, None;
    sub_level(sub_level): "", 0.0, 4.0, 0.0, false, false, None;
    unison_mix(unison_mix): "", 0.0, 1.0, 0.0, false, false, None;
    unison_detune_cents(unison_detune_cents): "cents", 0.0, 100.0, 0.0, false, false, None;
    hard_sync(hard_sync): "", 0.0, 1.0, 0.0, false, false, None;
    sync_sweep_semitones(sync_sweep_semitones): "semitones", 0.0, 48.0, 0.0, false, false, None;
    fm_mix(fm_mix): "", 0.0, 1.0, 0.0, false, false, None;
    fm_ratio(fm_ratio): "", 0.0, 32.0, 2.0, false, false, None;
    fm_depth(fm_depth): "", 0.0, 32.0, 0.0, false, false, None;
    fm_breath_curve(fm_breath_curve): "", 0.0, 8.0, 1.0, false, false, None;
    fm_attack_boost(fm_attack_boost): "", 0.0, 16.0, 0.0, false, false, None;
    fm_feedback(fm_feedback): "", 0.0, 2.0, 0.0, false, false, None;
    ring_mod(ring_mod): "", 0.0, 1.0, 0.0, false, false, None;
    drive(drive): "", 0.0, 8.0, 0.0, false, false, None;
    drive_asym(drive_asym): "", -2.0, 2.0, 0.0, false, false, None;
    vowel_mix(vowel_mix): "", 0.0, 1.0, 0.0, false, false, None;
    vowel_from(vowel_from): "", 0.0, 4.0, 1.0, false, false, None;
    vowel_to(vowel_to): "", 0.0, 4.0, 2.0, false, false, None;
    bite_growl(bite_growl): "", 0.0, 1.0, 0.0, false, false, None;
    ping_pong(ping_pong): "", 0.0, 1.0, 0.0, false, false, None;
}

/// The highest value of a choice.
const fn last(names: &[&str]) -> f32 {
    (names.len() - 1) as f32
}

params! {
    /// The numbers of a synth sound that belong to all its layers.
    SYNTH_PARAMS: SynthProfile;
    bend_range(bend_range): "semitones", 0.0, 24.0, 2.0, false, false, None;
    loudness_exp(loudness_exp): "", 0.05, 8.0, 1.3, false, false, None;
    attack_ms(attack_ms): "ms", 0.5, 2000.0, 8.0, true, false, None;
    release_ms(release_ms): "ms", 0.5, 10000.0, 60.0, true, false, None;
    glide_ms(glide_ms): "ms", 0.1, 2000.0, 12.0, true, false, None;
    leap_glide_ms(leap_glide_ms): "ms", 0.0, 2000.0, 0.0, false, false, None;
    slur_ms(slur_ms): "ms", 1.0, 1000.0, 25.0, true, false, None;
    slur_dip(slur_dip): "", 0.0, 1.0, 0.1, false, false, None;
    leap_dip(leap_dip): "", 0.0, 1.0, 0.1, false, false, None;
    scoop_cents(scoop_cents): "cents", -1200.0, 1200.0, 0.0, false, false, None;
    scoop_ms(scoop_ms): "ms", 1.0, 1000.0, 40.0, true, false, Some("scoop_cents");
    drift_cents(drift_cents): "cents", 0.0, 50.0, 2.0, false, false, None;
    drift_db(drift_db): "dB", 0.0, 6.0, 0.2, false, false, None;
    env1_attack_ms(env[0].attack_ms): "ms", 0.1, 5000.0, 2.0, true, false, None;
    env1_decay_ms(env[0].decay_ms): "ms", 1.0, 20000.0, 150.0, true, false, None;
    env1_sustain(env[0].sustain): "", 0.0, 1.0, 0.0, false, false, None;
    env1_release_ms(env[0].release_ms): "ms", 1.0, 10000.0, 80.0, true, false, None;
    env1_tongue(env[0].tongue): "", 0.0, 1.0, 1.0, false, false, None;
    env1_slur(env[0].slur): "", 0.0, 1.0, 0.0, false, false, None;
    env2_attack_ms(env[1].attack_ms): "ms", 0.1, 5000.0, 2.0, true, false, None;
    env2_decay_ms(env[1].decay_ms): "ms", 1.0, 20000.0, 150.0, true, false, None;
    env2_sustain(env[1].sustain): "", 0.0, 1.0, 0.0, false, false, None;
    env2_release_ms(env[1].release_ms): "ms", 1.0, 10000.0, 80.0, true, false, None;
    env2_tongue(env[1].tongue): "", 0.0, 1.0, 1.0, false, false, None;
    env2_slur(env[1].slur): "", 0.0, 1.0, 0.0, false, false, None;
    lfo1_shape(lfo[0].shape): "", 0.0, last(LfoShape::NAMES), 0.0, false, false, None, LfoShape::NAMES;
    lfo1_hz(lfo[0].rate_hz): "Hz", 0.01, 200.0, 5.0, true, false, None;
    lfo1_delay_ms(lfo[0].delay_ms): "ms", 0.0, 5000.0, 0.0, false, false, None;
    lfo1_fade_ms(lfo[0].fade_ms): "ms", 0.0, 5000.0, 0.0, false, false, None;
    lfo2_shape(lfo[1].shape): "", 0.0, last(LfoShape::NAMES), 0.0, false, false, None, LfoShape::NAMES;
    lfo2_hz(lfo[1].rate_hz): "Hz", 0.01, 200.0, 5.0, true, false, None;
    lfo2_delay_ms(lfo[1].delay_ms): "ms", 0.0, 5000.0, 0.0, false, false, None;
    lfo2_fade_ms(lfo[1].fade_ms): "ms", 0.0, 5000.0, 0.0, false, false, None;
    body1_hz(body[0].hz): "Hz", 20.0, 16000.0, 1000.0, true, false, Some("body1_db");
    body1_to_hz(body[0].to_hz): "Hz", 20.0, 16000.0, 1000.0, true, false, Some("body1_db");
    body1_db(body[0].db): "dB", -40.0, 40.0, 0.0, false, false, None;
    body1_octaves(body[0].octaves): "oct", 0.05, 6.0, 1.0, false, false, Some("body1_db");
    body2_hz(body[1].hz): "Hz", 20.0, 16000.0, 1000.0, true, false, Some("body2_db");
    body2_to_hz(body[1].to_hz): "Hz", 20.0, 16000.0, 1000.0, true, false, Some("body2_db");
    body2_db(body[1].db): "dB", -40.0, 40.0, 0.0, false, false, None;
    body2_octaves(body[1].octaves): "oct", 0.05, 6.0, 1.0, false, false, Some("body2_db");
    body3_hz(body[2].hz): "Hz", 20.0, 16000.0, 1000.0, true, false, Some("body3_db");
    body3_to_hz(body[2].to_hz): "Hz", 20.0, 16000.0, 1000.0, true, false, Some("body3_db");
    body3_db(body[2].db): "dB", -40.0, 40.0, 0.0, false, false, None;
    body3_octaves(body[2].octaves): "oct", 0.05, 6.0, 1.0, false, false, Some("body3_db");
    body_morph(morph): "", 0.0, 1.0, 0.0, false, false, None;
    drive_db(drive_db): "dB", 0.0, 48.0, 0.0, false, false, None;
    drive_bias(bias): "", -2.0, 2.0, 0.0, false, false, None;
    gain(gain): "", 0.0, 8.0, 1.0, false, false, None;
    chorus_mix(chorus_mix): "", 0.0, 1.0, 0.0, false, false, None;
    chorus_hz(chorus_hz): "Hz", 0.01, 10.0, 0.6, true, false, None;
    chorus_ms(chorus_ms): "ms", 0.0, 9.0, 2.5, false, false, None;
    delay_mix(delay_mix): "", 0.0, 1.0, 0.0, false, false, None;
    delay_ms(delay_ms): "ms", 1.0, 1500.0, 380.0, false, false, None;
    delay_feedback(delay_feedback): "", 0.0, 0.95, 0.3, false, false, None;
    delay_damp_hz(delay_damp_hz): "Hz", 100.0, 20000.0, 3500.0, true, false, None;
    delay_ping_pong(ping_pong): "", 0.0, 1.0, 0.0, false, false, None;
    hall_mix(hall_mix): "", 0.0, 1.0, 0.15, false, false, None;
    hall_s(hall_s): "s", 0.1, 20.0, 1.6, true, false, None;
    hall_damp_hz(hall_damp_hz): "Hz", 100.0, 20000.0, 5000.0, true, false, None;
}

params! {
    /// One layer of a synth sound.
    LAYER_PARAMS: Layer;
    kind(kind): "", 0.0, last(Kind::NAMES), 1.0, false, false, None, Kind::NAMES;
    level(level): "", 0.0, 4.0, 0.8, false, false, None;
    pan(pan): "", -1.0, 1.0, 0.0, false, false, None;
    semitones(semitones): "semitones", -48.0, 48.0, 0.0, false, false, None;
    cents(cents): "cents", -100.0, 100.0, 0.0, false, false, None;
    saw(saw): "", 0.0, 1.0, 1.0, false, false, None;
    pulse(pulse): "", 0.0, 1.0, 0.0, false, false, None;
    triangle(triangle): "", 0.0, 1.0, 0.0, false, false, None;
    sine(sine): "", 0.0, 1.0, 0.0, false, false, None;
    width(width): "", 0.02, 0.98, 0.5, false, false, None;
    voices(voices): "", 1.0, 7.0, 1.0, false, false, None;
    detune_cents(detune_cents): "cents", 0.0, 200.0, 0.0, false, false, None;
    spread(spread): "", 0.0, 1.0, 0.0, false, false, None;
    blend(blend): "", 0.0, 1.0, 1.0, false, false, None;
    sync_semitones(sync_semitones): "semitones", 0.0, 60.0, 0.0, false, false, None;
    fm_ratio(fm_ratio): "", 0.0, 32.0, 1.0, false, false, None;
    fm_index(fm_index): "", 0.0, 200.0, 0.0, false, false, None;
    fm_feedback(fm_feedback): "", 0.0, 1.2, 0.0, false, false, None;
    filter(filter): "", 0.0, last(Filter::NAMES), 0.0, false, false, None, Filter::NAMES;
    cutoff_hz(cutoff_hz): "Hz", 20.0, 20000.0, 2000.0, true, false, None;
    key_track(key_track): "", -1.0, 2.0, 0.5, false, false, None;
    resonance(resonance): "", 0.0, 1.0, 0.0, false, false, None;
    filter_drive_db(filter_drive_db): "dB", -24.0, 48.0, 0.0, false, false, None;
    highpass_hz(highpass_hz): "Hz", 0.0, 8000.0, 0.0, false, false, None;
}

params! {
    /// One entry of a synth sound's modulation: `amount` times `from` (times `via`) is added to `to`.
    ROUTE_PARAMS: Route;
    from(from): "", 0.0, last(Source::NAMES), 0.0, false, false, None, Source::NAMES;
    via(via): "", 0.0, last(Source::NAMES), 0.0, false, false, None, Source::NAMES;
    to(to): "", 0.0, last(Target::NAMES), 0.0, false, false, None, Target::NAMES;
    amount(amount): "", -200.0, 200.0, 0.0, false, false, None;
    curve(curve): "", 0.05, 8.0, 1.0, false, false, None;
    threshold(threshold): "", 0.0, 0.99, 0.0, false, false, None;
}

macro_rules! patch_params {
    ($($key:literal => $($field:tt).+;)+) => {
        /// The synth's patch: the stored bytes of the EWI format, each 0 to 127. Offsets such as
        /// tuning and curves are centred on 64.
        pub static PATCH_PARAMS: &[ParamDesc<EwiPatch>] = &[$(ParamDesc {
            key: $key,
            unit: "",
            min: 0.0,
            max: 127.0,
            default: 0.0,
            log: false,
            fit: false,
            applies_with: None,
            choices: &[],
            get: |p| Scalar::load(p.$($field).+),
            set: |p, v| p.$($field).+ = Scalar::store(v),
        }),+];
    };
}

patch_params! {
    "osc1.octave" => osc1.octave;
    "osc1.semitone" => osc1.semitone;
    "osc1.fine" => osc1.fine;
    "osc1.beat" => osc1.beat;
    "osc1.sawtooth" => osc1.sawtooth;
    "osc1.triangle" => osc1.triangle;
    "osc1.square" => osc1.square;
    "osc1.pulse_width" => osc1.pulse_width;
    "osc1.pwm_freq" => osc1.pwm_freq;
    "osc1.pwm_depth" => osc1.pwm_depth;
    "osc1.sweep_depth" => osc1.sweep_depth;
    "osc1.sweep_time" => osc1.sweep_time;
    "osc1.breath_depth" => osc1.breath_depth;
    "osc1.breath_attain" => osc1.breath_attain;
    "osc1.breath_curve" => osc1.breath_curve;
    "osc1.breath_threshold" => osc1.breath_threshold;
    "osc1.level" => osc1.level;
    "osc2.octave" => osc2.octave;
    "osc2.semitone" => osc2.semitone;
    "osc2.fine" => osc2.fine;
    "osc2.beat" => osc2.beat;
    "osc2.sawtooth" => osc2.sawtooth;
    "osc2.triangle" => osc2.triangle;
    "osc2.square" => osc2.square;
    "osc2.pulse_width" => osc2.pulse_width;
    "osc2.pwm_freq" => osc2.pwm_freq;
    "osc2.pwm_depth" => osc2.pwm_depth;
    "osc2.sweep_depth" => osc2.sweep_depth;
    "osc2.sweep_time" => osc2.sweep_time;
    "osc2.breath_depth" => osc2.breath_depth;
    "osc2.breath_attain" => osc2.breath_attain;
    "osc2.breath_curve" => osc2.breath_curve;
    "osc2.breath_threshold" => osc2.breath_threshold;
    "osc2.level" => osc2.level;
    "osc_filter1.mode" => osc_filter1.mode;
    "osc_filter1.freq" => osc_filter1.freq;
    "osc_filter1.q" => osc_filter1.q;
    "osc_filter1.key_follow" => osc_filter1.key_follow;
    "osc_filter1.breath_mod" => osc_filter1.breath_mod;
    "osc_filter1.lfo_freq" => osc_filter1.lfo_freq;
    "osc_filter1.lfo_depth" => osc_filter1.lfo_depth;
    "osc_filter1.lfo_breath" => osc_filter1.lfo_breath;
    "osc_filter1.lfo_threshold" => osc_filter1.lfo_threshold;
    "osc_filter1.sweep_depth" => osc_filter1.sweep_depth;
    "osc_filter1.sweep_time" => osc_filter1.sweep_time;
    "osc_filter1.breath_curve" => osc_filter1.breath_curve;
    "osc_filter2.mode" => osc_filter2.mode;
    "osc_filter2.freq" => osc_filter2.freq;
    "osc_filter2.q" => osc_filter2.q;
    "osc_filter2.key_follow" => osc_filter2.key_follow;
    "osc_filter2.breath_mod" => osc_filter2.breath_mod;
    "osc_filter2.lfo_freq" => osc_filter2.lfo_freq;
    "osc_filter2.lfo_depth" => osc_filter2.lfo_depth;
    "osc_filter2.lfo_breath" => osc_filter2.lfo_breath;
    "osc_filter2.lfo_threshold" => osc_filter2.lfo_threshold;
    "osc_filter2.sweep_depth" => osc_filter2.sweep_depth;
    "osc_filter2.sweep_time" => osc_filter2.sweep_time;
    "osc_filter2.breath_curve" => osc_filter2.breath_curve;
    "noise_filter1.mode" => noise_filter1.mode;
    "noise_filter1.freq" => noise_filter1.freq;
    "noise_filter1.q" => noise_filter1.q;
    "noise_filter1.key_follow" => noise_filter1.key_follow;
    "noise_filter1.breath_mod" => noise_filter1.breath_mod;
    "noise_filter1.lfo_freq" => noise_filter1.lfo_freq;
    "noise_filter1.lfo_depth" => noise_filter1.lfo_depth;
    "noise_filter1.lfo_breath" => noise_filter1.lfo_breath;
    "noise_filter1.lfo_threshold" => noise_filter1.lfo_threshold;
    "noise_filter1.sweep_depth" => noise_filter1.sweep_depth;
    "noise_filter1.sweep_time" => noise_filter1.sweep_time;
    "noise_filter1.breath_curve" => noise_filter1.breath_curve;
    "noise_filter2.mode" => noise_filter2.mode;
    "noise_filter2.freq" => noise_filter2.freq;
    "noise_filter2.q" => noise_filter2.q;
    "noise_filter2.key_follow" => noise_filter2.key_follow;
    "noise_filter2.breath_mod" => noise_filter2.breath_mod;
    "noise_filter2.lfo_freq" => noise_filter2.lfo_freq;
    "noise_filter2.lfo_depth" => noise_filter2.lfo_depth;
    "noise_filter2.lfo_breath" => noise_filter2.lfo_breath;
    "noise_filter2.lfo_threshold" => noise_filter2.lfo_threshold;
    "noise_filter2.sweep_depth" => noise_filter2.sweep_depth;
    "noise_filter2.sweep_time" => noise_filter2.sweep_time;
    "noise_filter2.breath_curve" => noise_filter2.breath_curve;
    "mixer.noise_time" => noise_time;
    "mixer.noise_breath" => noise_breath;
    "mixer.noise_level" => noise_level;
    "mixer.anti_alias_switch" => anti_alias_switch;
    "mixer.anti_alias_cutoff" => anti_alias_cutoff;
    "mixer.anti_alias_key_follow" => anti_alias_key_follow;
    "mixer.osc_filter_link" => osc_filter_link;
    "mixer.noise_filter_link" => noise_filter_link;
    "mixer.formant_filter" => formant_filter;
    "mixer.osc2_xfade" => osc2_xfade;
    "play.bend_range" => bend_range;
    "play.bend_step_mode" => bend_step_mode;
    "play.bite_vibrato" => bite_vibrato;
    "play.bite_tremolo" => bite_tremolo;
    "play.key_trigger" => key_trigger;
    "play.amp_level" => amp_level;
    "play.octave_level" => octave_level;
    "effects.chorus_switch" => chorus_switch;
    "effects.chorus_delay1" => chorus_delay1;
    "effects.chorus_mod_lev1" => chorus_mod_lev1;
    "effects.chorus_wet_lev1" => chorus_wet_lev1;
    "effects.chorus_delay2" => chorus_delay2;
    "effects.chorus_mod_lev2" => chorus_mod_lev2;
    "effects.chorus_wet_lev2" => chorus_wet_lev2;
    "effects.chorus_feedback" => chorus_feedback;
    "effects.chorus_lfo_freq" => chorus_lfo_freq;
    "effects.chorus_dry_level" => chorus_dry_level;
    "effects.delay_time" => delay_time;
    "effects.delay_feedback" => delay_feedback;
    "effects.delay_damp" => delay_damp;
    "effects.delay_level" => delay_level;
    "effects.delay_dry" => delay_dry;
    "effects.reverb_time" => reverb_time;
    "effects.reverb_damp" => reverb_damp;
    "effects.reverb_density" => reverb_density;
    "effects.reverb_level" => reverb_level;
    "effects.reverb_dry" => reverb_dry;
}

/// The definition of `key` in one table.
pub fn find<T>(table: &'static [ParamDesc<T>], key: &str) -> Option<&'static ParamDesc<T>> {
    table.iter().find(|p| p.key == key)
}
