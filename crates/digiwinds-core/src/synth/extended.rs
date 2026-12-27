//! Extended DigiWinds analog/hybrid synth parameters and built-in `dw-*` presets.
//!
//! Every [`EwiPreset`] embeds a valid 206-byte [`EwiPatch`] alongside optional [`SynthExt`]
//! extensions. Presets with `SynthExt::NONE` (`hardware_compatible = true`) use only the
//! EWI4000s signal path; `[DW+]` presets add
//! unison stereo spread, sub-oscillator, windowed hard-sync, breath-driven FM, ring modulation,
//! warm asymmetric tube drive, morphing 3-formant vowels, and stereo ping-pong FX.

use crate::ewi::map::InternalProgram;
use crate::ewi::patch::{EwiPatch, Filter, Osc, StoredNrpn, MODE_STORE, PATCH_NAME_LENGTH};
use crate::ewi::patch::{AKAI_ID, EWI4000S_ID, STATUS_EOX, STATUS_SYSEX, SYSEX_ALL_CHANNELS};

/// Vocal tract formant targets `[F1, F2, F3]` in Hz for breath-morphing vowel filtering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vowel {
    /// Closed rounded "oo" `[320, 800, 2400]` Hz.
    U,
    /// Warm mid-back "oh" `[450, 880, 2550]` Hz.
    O,
    /// Open singing "aah" `[730, 1150, 2850]` Hz.
    A,
    /// Bright front "eh" `[520, 1850, 2750]` Hz.
    E,
    /// High bright "ee" `[290, 2250, 3050]` Hz.
    I,
}

impl Vowel {
    pub const fn formants_hz(self) -> [f32; 3] {
        match self {
            Self::U => [320.0, 800.0, 2400.0],
            Self::O => [450.0, 880.0, 2550.0],
            Self::A => [730.0, 1150.0, 2850.0],
            Self::E => [520.0, 1850.0, 2750.0],
            Self::I => [290.0, 2250.0, 3050.0],
        }
    }
}

/// Beyond-hardware synthesis extensions for DigiWinds's analog/hybrid synth engine.
/// Plain `Copy` data so presets move across real-time command rings without heap allocation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SynthExt {
    /// Automatic fingered-legato glide time (10 → 90 %, ms) even when glide plate CC 65 is off.
    pub legato_glide_ms: f32,
    /// Sub-oscillator level (0..1) one octave below Osc 1.
    pub sub_level: f32,
    /// Stereo detuned unison mix (0..1) and per-side detune in cents.
    pub unison_mix: f32,
    pub unison_detune_cents: f32,
    /// Hard-sync Osc 2 to Osc 1, sweeping Osc 2 pitch upward in semitones with breath.
    pub hard_sync: bool,
    pub sync_sweep_semitones: f32,
    /// Phase-modulation (FM) hybrid layer: mix (0..1), modulator:carrier ratio, breath-scaled
    /// modulation index, breath curve exponent, note-on chime transient boost, and self-feedback.
    pub fm_mix: f32,
    pub fm_ratio: f32,
    pub fm_depth: f32,
    pub fm_breath_curve: f32,
    pub fm_attack_boost: f32,
    pub fm_feedback: f32,
    /// Breath-scaled ring modulation between Osc 1 and Osc 2 (0..1).
    pub ring_mod: f32,
    /// Breath-responsive asymmetric warm tube saturation (0 = bypass).
    pub drive: f32,
    pub drive_asym: f32,
    /// Continuous 3-formant vowel morphing driven by breath and upward bite (0 = bypass).
    pub vowel_mix: f32,
    pub vowel_from: Vowel,
    pub vowel_to: Vowel,
    /// Throat growl / amplitude-timbre modulation driven by fast jaw vibrato (0..1).
    pub bite_growl: f32,
    /// Stereo ping-pong cross-feedback share on the delay line (0 = straight stereo echo, 1 = full ping-pong).
    pub ping_pong: f32,
}

impl SynthExt {
    pub const NONE: Self = Self {
        legato_glide_ms: 0.0,
        sub_level: 0.0,
        unison_mix: 0.0,
        unison_detune_cents: 0.0,
        hard_sync: false,
        sync_sweep_semitones: 0.0,
        fm_mix: 0.0,
        fm_ratio: 2.0,
        fm_depth: 0.0,
        fm_breath_curve: 1.0,
        fm_attack_boost: 0.0,
        fm_feedback: 0.0,
        ring_mod: 0.0,
        drive: 0.0,
        drive_asym: 0.0,
        vowel_mix: 0.0,
        vowel_from: Vowel::O,
        vowel_to: Vowel::A,
        bite_growl: 0.0,
        ping_pong: 0.0,
    };

    pub fn is_hardware_only(&self) -> bool {
        *self == Self::NONE
    }
}

impl Default for SynthExt {
    fn default() -> Self {
        Self::NONE
    }
}

/// A named DigiWinds synth instrument: a hardware-valid base [`EwiPatch`] plus optional [`SynthExt`].
#[derive(Debug, Clone, PartialEq)]
pub struct EwiPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub ref_note: u8,
    pub hardware_compatible: bool,
    pub patch: EwiPatch,
    pub ext: SynthExt,
}

const fn pad_name(s: &str) -> [u8; PATCH_NAME_LENGTH] {
    let bytes = s.as_bytes();
    let mut out = [b' '; PATCH_NAME_LENGTH];
    let mut i = 0;
    while i < bytes.len() && i < PATCH_NAME_LENGTH {
        out[i] = bytes[i];
        i += 1;
    }
    out
}

const fn base_osc(msb: u8) -> Osc {
    Osc {
        nrpn: StoredNrpn::new(msb, 18, 0),
        octave: 64,
        semitone: 64,
        fine: 64,
        beat: 64,
        filler: 0,
        sawtooth: 100,
        triangle: 0,
        square: 0,
        pulse_width: 64,
        pwm_freq: 0,
        pwm_depth: 0,
        sweep_depth: 64,
        sweep_time: 0,
        breath_depth: 64,
        breath_attain: 18,
        breath_curve: 64,
        breath_threshold: 0,
        level: 110,
    }
}

const fn off_filter(msb: u8) -> Filter {
    Filter {
        nrpn: StoredNrpn::new(msb, 12, 0),
        mode: 4, // Off
        freq: 84,
        q: 12,
        key_follow: 64,
        breath_mod: 0,
        lfo_freq: 0,
        lfo_depth: 0,
        lfo_breath: 64,
        lfo_threshold: 0,
        sweep_depth: 64,
        sweep_time: 0,
        breath_curve: 64,
    }
}

const fn base_patch(slot: u8, patch_name: &str) -> EwiPatch {
    let internal = match InternalProgram::new(slot) {
        Ok(p) => p,
        Err(_) => unreachable!(),
    };
    EwiPatch {
        header: [STATUS_SYSEX, AKAI_ID, EWI4000S_ID, SYSEX_ALL_CHANNELS],
        mode: MODE_STORE,
        internal_program: internal,
        fillers: [69, 52, 107, 9, 38, 6],
        name: pad_name(patch_name),
        osc1: base_osc(64),
        osc2: Osc { level: 0, ..base_osc(65) },
        osc_filter1: Filter {
            mode: 0, // LowPass
            freq: 102,
            q: 18,
            key_follow: 70,
            breath_mod: 84,
            breath_curve: 68,
            ..off_filter(72)
        },
        osc_filter2: off_filter(73),
        noise_filter1: Filter {
            mode: 2, // BandPass
            freq: 98,
            q: 24,
            key_follow: 73,
            breath_mod: 40,
            ..off_filter(74)
        },
        noise_filter2: off_filter(75),
        anti_alias_nrpn: StoredNrpn::new(79, 3, 0),
        anti_alias_switch: 1,
        anti_alias_cutoff: 76,
        anti_alias_key_follow: 12,
        noise_nrpn: StoredNrpn::new(80, 3, 0),
        noise_time: 0,
        noise_breath: 96,
        noise_level: 0,
        misc_nrpn: StoredNrpn::new(81, 10, 0),
        bend_range: 2,
        bend_step_mode: 0,
        bite_vibrato: 48,
        osc_filter_link: 1,
        noise_filter_link: 0,
        formant_filter: 0,
        osc2_xfade: 0,
        key_trigger: 0,
        filler10: 0,
        chorus_switch: 1,
        amp_nrpn: StoredNrpn::new(88, 3, 0),
        bite_tremolo: 0,
        amp_level: 112,
        octave_level: 84,
        chorus_nrpn: StoredNrpn::new(112, 9, 0),
        chorus_delay1: 42,
        chorus_mod_lev1: 36,
        chorus_wet_lev1: 58,
        chorus_delay2: 56,
        chorus_mod_lev2: 40,
        chorus_wet_lev2: 58,
        chorus_feedback: 22,
        chorus_lfo_freq: 24,
        chorus_dry_level: 115,
        delay_nrpn: StoredNrpn::new(113, 5, 0),
        delay_time: 44,
        delay_feedback: 34,
        delay_damp: 78,
        delay_level: 20,
        delay_dry: 120,
        reverb_nrpn: StoredNrpn::new(114, 5, 0),
        reverb_dry: 118,
        reverb_level: 44,
        reverb_density: 88,
        reverb_time: 52,
        reverb_damp: 64,
        trailer: STATUS_EOX,
    }
}

// ---- 8 DigiWinds Synth Presets (3 Hardware-Compatible [HW], 5 Extended [DW+]) ----

/// Classic dual-saw singing lead (100% EWI4000s compatible).
pub static DW_ANALOG_LEAD: EwiPreset = EwiPreset {
    id: "dw-analog-lead",
    name: "dw-analog-lead · Singing Lead [HW]",
    ref_note: 64,
    hardware_compatible: true,
    patch: EwiPatch {
        osc1: Osc {
            sawtooth: 115,
            square: 38,
            pulse_width: 48,
            pwm_freq: 22,
            pwm_depth: 18,
            breath_attain: 12,
            breath_curve: 60,
            level: 116,
            ..base_osc(64)
        },
        osc2: Osc {
            fine: 70, // +6 cents
            beat: 68,
            sawtooth: 110,
            square: 25,
            pulse_width: 76,
            pwm_freq: 17,
            pwm_depth: 22,
            breath_threshold: 16,
            breath_attain: 22,
            breath_curve: 72,
            level: 102,
            ..base_osc(65)
        },
        osc_filter1: Filter {
            mode: 0, // LP
            freq: 100,
            q: 26,
            key_follow: 71,
            breath_mod: 96,
            breath_curve: 68,
            sweep_depth: 69,
            sweep_time: 18,
            ..off_filter(72)
        },
        osc_filter2: Filter {
            mode: 0, // Cascaded warm LP polish
            freq: 92,
            q: 16,
            key_follow: 70,
            breath_mod: 64,
            breath_curve: 64,
            ..off_filter(73)
        },
        noise_level: 4,
        noise_breath: 105,
        formant_filter: 1, // Woodwind vocal mid-focus
        amp_level: 127,
        delay_time: 40,
        delay_feedback: 32,
        delay_damp: 82,
        delay_level: 24,
        reverb_level: 46,
        reverb_time: 54,
        ..base_patch(0, "dw-analog-lead")
    },
    ext: SynthExt::NONE,
};

/// Warm flugel/brass synth lead (100% EWI4000s compatible).
pub static DW_VELVET_HORN: EwiPreset = EwiPreset {
    id: "dw-velvet-horn",
    name: "dw-velvet-horn · Velvet Flugel [HW]",
    ref_note: 62,
    hardware_compatible: true,
    patch: EwiPatch {
        osc1: Osc {
            sawtooth: 92,
            triangle: 88,
            sweep_depth: 61, // subtle upward lip scoop on tongued attacks
            sweep_time: 22,
            breath_attain: 16,
            breath_curve: 66,
            level: 118,
            ..base_osc(64)
        },
        osc2: Osc {
            octave: 63, // -1 octave warm foundation
            fine: 66,
            triangle: 110,
            sawtooth: 35,
            breath_threshold: 10,
            breath_attain: 24,
            breath_curve: 70,
            level: 54,
            ..base_osc(65)
        },
        osc_filter1: Filter {
            mode: 0, // LP: velvety dark at pp-mf, golden brass bloom at ff
            freq: 96,
            q: 22,
            key_follow: 72,
            breath_mod: 98,
            breath_curve: 82,
            sweep_depth: 72,
            sweep_time: 20,
            ..off_filter(72)
        },
        osc_filter2: Filter {
            mode: 0,
            freq: 84,
            q: 14,
            key_follow: 68,
            breath_mod: 78,
            breath_curve: 76,
            ..off_filter(73)
        },
        key_trigger: 0,
        noise_level: 3,
        noise_breath: 90,
        chorus_switch: 1,
        chorus_wet_lev1: 42,
        chorus_wet_lev2: 42,
        delay_level: 14,
        reverb_level: 52,
        reverb_time: 58,
        amp_level: 127,
        ..base_patch(1, "dw-velvet-horn")
    },
    ext: SynthExt::NONE,
};

/// Expressive woody-airy analog flute/pipe with key-tracked breath chiff (100% EWI4000s compatible).
pub static DW_BAMBOO_AIR: EwiPreset = EwiPreset {
    id: "dw-bamboo-air",
    name: "dw-bamboo-air · Whisper Pipe [HW]",
    ref_note: 69,
    hardware_compatible: true,
    patch: EwiPatch {
        osc1: Osc {
            sawtooth: 0,
            triangle: 120,
            square: 34,
            pulse_width: 30,
            pwm_freq: 19,
            pwm_depth: 16,
            breath_attain: 14,
            breath_curve: 60,
            level: 118,
            ..base_osc(64)
        },
        osc2: Osc {
            octave: 65, // +1 octave harmonic shimmer on louder breath
            fine: 67,
            sawtooth: 0,
            triangle: 110,
            breath_threshold: 42,
            breath_attain: 35,
            breath_curve: 78,
            level: 38,
            ..base_osc(65)
        },
        osc_filter1: Filter {
            mode: 0,
            freq: 100,
            q: 16,
            key_follow: 72,
            breath_mod: 74,
            breath_curve: 64,
            ..off_filter(72)
        },
        noise_filter1: Filter {
            mode: 2, // BandPass chiff & air halo rising with pitch
            freq: 89,
            q: 28,
            key_follow: 75,
            breath_mod: 52,
            sweep_depth: 82,
            sweep_time: 16,
            ..off_filter(74)
        },
        noise_filter2: Filter { mode: 0, freq: 98, q: 12, key_follow: 73, breath_mod: 40, ..off_filter(75) },
        noise_filter_link: 1,
        noise_level: 15,
        noise_breath: 112,
        formant_filter: 1,
        key_trigger: 1, // Multi-trigger for subtle air-chiff per note
        delay_time: 48,
        delay_feedback: 28,
        delay_damp: 86,
        delay_level: 22,
        reverb_level: 56,
        reverb_time: 62,
        amp_level: 127,
        ..base_patch(2, "dw-bamboo-air")
    },
    ext: SynthExt::NONE,
};

/// Breath-driven analog reed: asymmetric tube drive, sub-octave warmth,
/// breath-morphing vocal formants, and liquid fingered-legato portamento.
pub static DW_LYRIC_REED: EwiPreset = EwiPreset {
    id: "dw-lyric-reed",
    name: "dw-lyric-reed · Lyric Prime [DW+]",
    ref_note: 62,
    hardware_compatible: false,
    patch: EwiPatch {
        osc1: Osc {
            sawtooth: 75,
            square: 95,
            pulse_width: 28, // reed-like asymmetric pulse
            pwm_freq: 14,
            pwm_depth: 12,
            breath_attain: 10,
            breath_curve: 58,
            level: 115,
            ..base_osc(64)
        },
        osc2: Osc {
            fine: 68,
            sawtooth: 85,
            triangle: 45,
            breath_threshold: 20,
            breath_attain: 22,
            breath_curve: 68,
            level: 78,
            ..base_osc(65)
        },
        osc_filter1: Filter {
            mode: 0,
            freq: 98,
            q: 28,
            key_follow: 70,
            breath_mod: 92,
            breath_curve: 66,
            ..off_filter(72)
        },
        noise_level: 4,
        noise_breath: 100,
        chorus_wet_lev1: 48,
        chorus_wet_lev2: 48,
        delay_time: 42,
        delay_feedback: 26,
        delay_level: 18,
        reverb_level: 42,
        amp_level: 68,
        ..base_patch(3, "dw-lyric-reed")
    },
    ext: SynthExt {
        legato_glide_ms: 18.0,
        sub_level: 0.28,
        unison_mix: 0.22,
        unison_detune_cents: 5.5,
        drive: 2.4,
        drive_asym: 0.22,
        vowel_mix: 0.38,
        vowel_from: Vowel::O,
        vowel_to: Vowel::A,
        bite_growl: 0.25,
        ping_pong: 0.35,
        ..SynthExt::NONE
    },
};

/// Breath-swept windowed hard-sync lead: sweet reed at pp, soaring cry at ff.
pub static DW_SYNC_CRY: EwiPreset = EwiPreset {
    id: "dw-sync-cry",
    name: "dw-sync-cry · Analog Sync [DW+]",
    ref_note: 64,
    hardware_compatible: false,
    patch: EwiPatch {
        osc1: Osc { sawtooth: 100, triangle: 40, breath_attain: 10, breath_curve: 58, level: 112, ..base_osc(64) },
        osc2: Osc {
            semitone: 69, // starts +5 st above master, swept further by breath
            fine: 66,
            sawtooth: 115,
            square: 35,
            pulse_width: 56,
            breath_attain: 14,
            breath_curve: 68,
            level: 112,
            ..base_osc(65)
        },
        osc_filter1: Filter {
            mode: 0,
            freq: 102,
            q: 24,
            key_follow: 71,
            breath_mod: 86,
            breath_curve: 66,
            ..off_filter(72)
        },
        noise_level: 2,
        chorus_wet_lev1: 52,
        chorus_wet_lev2: 52,
        delay_time: 52,
        delay_feedback: 38,
        delay_damp: 74,
        delay_level: 28,
        reverb_level: 48,
        amp_level: 70,
        ..base_patch(4, "dw-sync-cry")
    },
    ext: SynthExt {
        legato_glide_ms: 22.0,
        sub_level: 0.24,
        unison_mix: 0.28,
        unison_detune_cents: 6.5,
        hard_sync: true,
        sync_sweep_semitones: 24.0,
        drive: 2.1,
        drive_asym: 0.15,
        bite_growl: 0.20,
        ping_pong: 0.65,
        ..SynthExt::NONE
    },
};

/// Lush cinematic solo wind-brass with stereo unison, HP+LP resonators & ring shimmer.
pub static DW_CINEMA_BRASS: EwiPreset = EwiPreset {
    id: "dw-cinema-brass",
    name: "dw-cinema-brass · Cinema Brass [DW+]",
    ref_note: 60,
    hardware_compatible: false,
    patch: EwiPatch {
        osc1: Osc {
            sawtooth: 120,
            square: 28,
            pulse_width: 60,
            pwm_freq: 18,
            pwm_depth: 26,
            sweep_depth: 61, // subtle pitch-ribbon scoop
            sweep_time: 26,
            breath_attain: 16,
            breath_curve: 64,
            level: 114,
            ..base_osc(64)
        },
        osc2: Osc {
            fine: 72, // +8 cents
            beat: 70,
            sawtooth: 115,
            triangle: 45,
            breath_threshold: 14,
            breath_attain: 24,
            breath_curve: 74,
            level: 104,
            ..base_osc(65)
        },
        osc_filter1: Filter {
            mode: 1, // Resonant HighPass warmth bump near the fundamental
            freq: 48,
            q: 28,
            key_follow: 75,
            breath_mod: 0,
            ..off_filter(72)
        },
        osc_filter2: Filter {
            mode: 0, // Expressive breath-swept LowPass
            freq: 100,
            q: 26,
            key_follow: 70,
            breath_mod: 96,
            breath_curve: 78,
            sweep_depth: 70,
            sweep_time: 28,
            ..off_filter(73)
        },
        osc_filter_link: 2,
        noise_level: 3,
        chorus_wet_lev1: 68,
        chorus_wet_lev2: 68,
        chorus_lfo_freq: 20,
        delay_time: 58,
        delay_feedback: 36,
        delay_damp: 80,
        delay_level: 26,
        reverb_level: 68,
        reverb_time: 76,
        reverb_density: 96,
        amp_level: 74,
        ..base_patch(5, "dw-cinema-brass")
    },
    ext: SynthExt {
        legato_glide_ms: 25.0,
        sub_level: 0.22,
        unison_mix: 0.52,
        unison_detune_cents: 9.0,
        ring_mod: 0.14,
        drive: 1.6,
        drive_asym: 0.12,
        ping_pong: 0.55,
        ..SynthExt::NONE
    },
};

/// Crystalline hybrid Phase-Modulation (FM) + warm analog wind instrument.
pub static DW_CRYSTAL_FM: EwiPreset = EwiPreset {
    id: "dw-crystal-fm",
    name: "dw-crystal-fm · Glass FM Reed [DW+]",
    ref_note: 67,
    hardware_compatible: false,
    patch: EwiPatch {
        osc1: Osc {
            sawtooth: 0,
            triangle: 115,
            square: 24,
            pulse_width: 50,
            breath_attain: 10,
            breath_curve: 56,
            level: 114,
            ..base_osc(64)
        },
        osc2: Osc {
            octave: 65,
            fine: 67,
            sawtooth: 0,
            triangle: 90,
            breath_threshold: 30,
            breath_attain: 26,
            breath_curve: 72,
            level: 50,
            ..base_osc(65)
        },
        osc_filter1: Filter {
            mode: 0,
            freq: 106,
            q: 14,
            key_follow: 72,
            breath_mod: 80,
            breath_curve: 66,
            ..off_filter(72)
        },
        key_trigger: 1,
        noise_level: 5,
        noise_breath: 95,
        chorus_wet_lev1: 60,
        chorus_wet_lev2: 60,
        delay_time: 50,
        delay_feedback: 36,
        delay_damp: 72,
        delay_level: 28,
        reverb_level: 58,
        reverb_time: 66,
        amp_level: 98,
        ..base_patch(6, "dw-crystal-fm")
    },
    ext: SynthExt {
        legato_glide_ms: 14.0,
        sub_level: 0.18,
        unison_mix: 0.30,
        unison_detune_cents: 6.0,
        fm_mix: 0.72,
        fm_ratio: 2.0,
        fm_depth: 2.35,
        fm_breath_curve: 1.35,
        fm_attack_boost: 0.55,
        fm_feedback: 0.24,
        ping_pong: 0.70,
        ..SynthExt::NONE
    },
};

/// Singing vocal-formant synth lead: breath & bite morph smoothly from warm "oo" to operatic "aah".
pub static DW_VOX_SERAPH: EwiPreset = EwiPreset {
    id: "dw-vox-seraph",
    name: "dw-vox-seraph · Choir Morph [DW+]",
    ref_note: 65,
    hardware_compatible: false,
    patch: EwiPatch {
        osc1: Osc {
            sawtooth: 110,
            square: 55,
            pulse_width: 34,
            pwm_freq: 20,
            pwm_depth: 18,
            sweep_depth: 62,
            sweep_time: 20,
            breath_attain: 14,
            breath_curve: 60,
            level: 116,
            ..base_osc(64)
        },
        osc2: Osc {
            fine: 71,
            beat: 67,
            sawtooth: 105,
            triangle: 50,
            breath_threshold: 12,
            breath_attain: 20,
            breath_curve: 66,
            level: 96,
            ..base_osc(65)
        },
        osc_filter1: Filter {
            mode: 0,
            freq: 102,
            q: 18,
            key_follow: 68,
            breath_mod: 84,
            breath_curve: 64,
            ..off_filter(72)
        },
        noise_level: 6,
        noise_breath: 108,
        chorus_wet_lev1: 62,
        chorus_wet_lev2: 62,
        delay_time: 46,
        delay_feedback: 30,
        delay_level: 22,
        reverb_level: 62,
        reverb_time: 70,
        amp_level: 60,
        ..base_patch(7, "dw-vox-seraph")
    },
    ext: SynthExt {
        legato_glide_ms: 28.0,
        sub_level: 0.26,
        unison_mix: 0.48,
        unison_detune_cents: 8.0,
        drive: 1.5,
        drive_asym: 0.14,
        vowel_mix: 0.72,
        vowel_from: Vowel::U,
        vowel_to: Vowel::A,
        bite_growl: 0.15,
        ping_pong: 0.50,
        ..SynthExt::NONE
    },
};

pub static DW_SYNTH_PRESETS: [&EwiPreset; 8] = [
    &DW_ANALOG_LEAD,
    &DW_VELVET_HORN,
    &DW_BAMBOO_AIR,
    &DW_LYRIC_REED,
    &DW_SYNC_CRY,
    &DW_CINEMA_BRASS,
    &DW_CRYSTAL_FM,
    &DW_VOX_SERAPH,
];

pub fn ewi_preset_by_id(id: &str) -> Option<&'static EwiPreset> {
    DW_SYNTH_PRESETS.iter().copied().find(|p| p.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::Engine;

    const SR: f32 = 48_000.0;

    fn rms(buf: &[f32]) -> f32 {
        (buf.iter().map(|s| s * s).sum::<f32>() / buf.len().max(1) as f32).sqrt()
    }

    fn peak(buf: &[f32]) -> f32 {
        buf.iter().fold(0.0f32, |p, s| p.max(s.abs()))
    }

    #[test]
    fn every_synth_preset_patch_is_valid_sysex_and_round_trips() {
        let mut hw_count = 0;
        let mut ext_count = 0;
        for preset in DW_SYNTH_PRESETS {
            assert!(preset.id.starts_with("dw-"), "missing dw- prefix: {}", preset.id);
            let bytes = preset.patch.to_bytes();
            assert!(bytes[4..205].iter().all(|&b| b <= 127), "{} non-7-bit payload byte", preset.id);
            let decoded = EwiPatch::from_bytes(&bytes).expect("valid 206-byte EwiPatch");
            assert_eq!(decoded, preset.patch, "{} failed round-trip", preset.id);
            assert_eq!(
                preset.hardware_compatible,
                preset.ext.is_hardware_only(),
                "{} compatibility mismatch",
                preset.id
            );
            if preset.hardware_compatible {
                hw_count += 1;
            } else {
                ext_count += 1;
            }
        }
        assert!(hw_count >= 3 && ext_count >= 5);
    }

    #[test]
    fn every_synth_preset_is_playable_dynamic_bounded_and_stereo() {
        for preset in DW_SYNTH_PRESETS {
            let mut idle = Engine::new(SR);
            idle.midi(0xb0, 2, 127);
            let (mut il, mut ir) = (vec![0.0; 512], vec![0.0; 512]);
            idle.render_stereo(&preset.patch, &preset.ext, &mut il, &mut ir);
            assert!(peak(&il) < 1e-6 && peak(&ir) < 1e-6, "{} leaked without gate", preset.id);

            for note in [42u8, 60, 78, 92] {
                let mut eng = Engine::new(SR);
                eng.midi(0xb0, 2, 115);
                eng.midi(0x90, note, 100);
                let (mut l, mut r) = (vec![0.0; 12_000], vec![0.0; 12_000]);
                eng.render_stereo(&preset.patch, &preset.ext, &mut l, &mut r);
                assert!(l.iter().chain(&r).all(|s| s.is_finite()), "{} note {note} non-finite", preset.id);
                assert!(peak(&l).max(peak(&r)) <= 0.901, "{} note {note} exceeded limiter", preset.id);
                assert!(rms(&l[4000..]) > 0.015, "{} note {note} too quiet", preset.id);
            }

            // More breath is louder, and stereo FX / unison decorrelate L and R.
            let render_at = |breath: u8| {
                let mut eng = Engine::new(SR);
                eng.midi(0xb0, 2, breath);
                eng.midi(0x90, preset.ref_note, 100);
                let (mut l, mut r) = (vec![0.0; 14_400], vec![0.0; 14_400]);
                eng.render_stereo(&preset.patch, &preset.ext, &mut l, &mut r);
                (l, r)
            };
            let (sl, _) = render_at(32);
            let (ll, lr) = render_at(118);
            assert!(rms(&ll[4800..]) > rms(&sl[4800..]) * 1.4, "{} weak breath dynamics", preset.id);
            let side_rms = rms(&ll.iter().zip(&lr).map(|(a, b)| a - b).collect::<Vec<_>>());
            assert!(side_rms > 1e-3, "{} has no stereo width", preset.id);
        }
    }
}
