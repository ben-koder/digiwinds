//! Typed 206-byte EWI4000s program.

use crate::ewi::map::InternalProgram;
use crate::{Error, Result};

/// What frames a program: a MIDI system exclusive message of the instrument.
pub(crate) const STATUS_SYSEX: u8 = 0xf0;
pub(crate) const STATUS_EOX: u8 = 0xf7;
pub(crate) const AKAI_ID: u8 = 0x47;
pub(crate) const EWI4000S_ID: u8 = 0x64;
pub(crate) const SYSEX_ALL_CHANNELS: u8 = 0x7f;

pub const PATCH_LENGTH: usize = 206;
pub const PATCH_NAME_LENGTH: usize = 32;

pub const MODE_STORE: u8 = 0x00;

pub const OSC_BLOCK: usize = 21;
pub const FILTER_BLOCK: usize = 15;
pub const NRPN_PREFIX: usize = 3;

const NAME_OFFSET: usize = 12;
const OSC1_OFFSET: usize = 44;
const OSC2_OFFSET: usize = 65;
const OSC_FILTER1_OFFSET: usize = 86;
const OSC_FILTER2_OFFSET: usize = 101;
const NOISE_FILTER1_OFFSET: usize = 116;
const NOISE_FILTER2_OFFSET: usize = 131;
const ANTI_ALIAS_OFFSET: usize = 146;
const NOISE_OFFSET: usize = 152;
const MISC_OFFSET: usize = 158;
const AMP_OFFSET: usize = 171;
const CHORUS_OFFSET: usize = 177;
const DELAY_OFFSET: usize = 189;
const REVERB_OFFSET: usize = 197;

/// Three-byte NRPN prefix stored inside the dump (`lsb`, `msb`, `offset`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoredNrpn {
    pub lsb: u8,
    pub msb: u8,
    pub offset: u8,
}

impl StoredNrpn {
    pub const fn new(lsb: u8, msb: u8, offset: u8) -> Self {
        Self { lsb, msb, offset }
    }

    fn decode(raw: &[u8]) -> Self {
        Self { lsb: raw[0], msb: raw[1], offset: raw[2] }
    }

    fn encode(self, out: &mut [u8]) {
        out[0] = self.lsb;
        out[1] = self.msb;
        out[2] = self.offset;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Osc {
    pub nrpn: StoredNrpn,
    pub octave: u8,
    pub semitone: u8,
    pub fine: u8,
    pub beat: u8,
    pub filler: u8,
    pub sawtooth: u8,
    pub triangle: u8,
    pub square: u8,
    pub pulse_width: u8,
    pub pwm_freq: u8,
    pub pwm_depth: u8,
    pub sweep_depth: u8,
    pub sweep_time: u8,
    pub breath_depth: u8,
    pub breath_attain: u8,
    pub breath_curve: u8,
    pub breath_threshold: u8,
    pub level: u8,
}

impl Osc {
    fn decode(raw: &[u8]) -> Self {
        Self {
            nrpn: StoredNrpn::decode(&raw[0..3]),
            octave: raw[3],
            semitone: raw[4],
            fine: raw[5],
            beat: raw[6],
            filler: raw[7],
            sawtooth: raw[8],
            triangle: raw[9],
            square: raw[10],
            pulse_width: raw[11],
            pwm_freq: raw[12],
            pwm_depth: raw[13],
            sweep_depth: raw[14],
            sweep_time: raw[15],
            breath_depth: raw[16],
            breath_attain: raw[17],
            breath_curve: raw[18],
            breath_threshold: raw[19],
            level: raw[20],
        }
    }

    fn encode(&self, out: &mut [u8]) {
        self.nrpn.encode(&mut out[0..3]);
        out[3] = self.octave;
        out[4] = self.semitone;
        out[5] = self.fine;
        out[6] = self.beat;
        out[7] = self.filler;
        out[8] = self.sawtooth;
        out[9] = self.triangle;
        out[10] = self.square;
        out[11] = self.pulse_width;
        out[12] = self.pwm_freq;
        out[13] = self.pwm_depth;
        out[14] = self.sweep_depth;
        out[15] = self.sweep_time;
        out[16] = self.breath_depth;
        out[17] = self.breath_attain;
        out[18] = self.breath_curve;
        out[19] = self.breath_threshold;
        out[20] = self.level;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    pub nrpn: StoredNrpn,
    pub mode: u8,
    pub freq: u8,
    pub q: u8,
    pub key_follow: u8,
    pub breath_mod: u8,
    pub lfo_freq: u8,
    pub lfo_depth: u8,
    pub lfo_breath: u8,
    pub lfo_threshold: u8,
    pub sweep_depth: u8,
    pub sweep_time: u8,
    pub breath_curve: u8,
}

impl Filter {
    fn decode(raw: &[u8]) -> Self {
        Self {
            nrpn: StoredNrpn::decode(&raw[0..3]),
            mode: raw[3],
            freq: raw[4],
            q: raw[5],
            key_follow: raw[6],
            breath_mod: raw[7],
            lfo_freq: raw[8],
            lfo_depth: raw[9],
            lfo_breath: raw[10],
            lfo_threshold: raw[11],
            sweep_depth: raw[12],
            sweep_time: raw[13],
            breath_curve: raw[14],
        }
    }

    fn encode(&self, out: &mut [u8]) {
        self.nrpn.encode(&mut out[0..3]);
        out[3] = self.mode;
        out[4] = self.freq;
        out[5] = self.q;
        out[6] = self.key_follow;
        out[7] = self.breath_mod;
        out[8] = self.lfo_freq;
        out[9] = self.lfo_depth;
        out[10] = self.lfo_breath;
        out[11] = self.lfo_threshold;
        out[12] = self.sweep_depth;
        out[13] = self.sweep_time;
        out[14] = self.breath_curve;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EwiPatch {
    pub header: [u8; 4],
    pub mode: u8,
    pub internal_program: InternalProgram,
    pub fillers: [u8; 6],
    pub name: [u8; PATCH_NAME_LENGTH],
    pub osc1: Osc,
    pub osc2: Osc,
    pub osc_filter1: Filter,
    pub osc_filter2: Filter,
    pub noise_filter1: Filter,
    pub noise_filter2: Filter,
    pub anti_alias_nrpn: StoredNrpn,
    pub anti_alias_switch: u8,
    pub anti_alias_cutoff: u8,
    pub anti_alias_key_follow: u8,
    pub noise_nrpn: StoredNrpn,
    pub noise_time: u8,
    pub noise_breath: u8,
    pub noise_level: u8,
    pub misc_nrpn: StoredNrpn,
    pub bend_range: u8,
    pub bend_step_mode: u8,
    pub bite_vibrato: u8,
    pub osc_filter_link: u8,
    pub noise_filter_link: u8,
    pub formant_filter: u8,
    pub osc2_xfade: u8,
    pub key_trigger: u8,
    pub filler10: u8,
    pub chorus_switch: u8,
    pub amp_nrpn: StoredNrpn,
    pub bite_tremolo: u8,
    pub amp_level: u8,
    pub octave_level: u8,
    pub chorus_nrpn: StoredNrpn,
    pub chorus_delay1: u8,
    pub chorus_mod_lev1: u8,
    pub chorus_wet_lev1: u8,
    pub chorus_delay2: u8,
    pub chorus_mod_lev2: u8,
    pub chorus_wet_lev2: u8,
    pub chorus_feedback: u8,
    pub chorus_lfo_freq: u8,
    pub chorus_dry_level: u8,
    pub delay_nrpn: StoredNrpn,
    pub delay_time: u8,
    pub delay_feedback: u8,
    pub delay_damp: u8,
    pub delay_level: u8,
    pub delay_dry: u8,
    pub reverb_nrpn: StoredNrpn,
    pub reverb_dry: u8,
    pub reverb_level: u8,
    pub reverb_density: u8,
    pub reverb_time: u8,
    pub reverb_damp: u8,
    pub trailer: u8,
}

impl EwiPatch {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() != PATCH_LENGTH {
            return Err(Error::Truncated { expected: PATCH_LENGTH, actual: bytes.len() });
        }
        if bytes[0] != STATUS_SYSEX {
            return Err(Error::InvalidSysexHeader);
        }
        if bytes[1] != AKAI_ID {
            return Err(Error::InvalidManufacturer { found: bytes[1] });
        }
        if bytes[2] != EWI4000S_ID {
            return Err(Error::InvalidModel { found: bytes[2] });
        }
        if bytes[PATCH_LENGTH - 1] != STATUS_EOX {
            return Err(Error::InvalidSysexTrailer);
        }

        let mut header = [0u8; 4];
        header.copy_from_slice(&bytes[0..4]);
        let mut fillers = [0u8; 6];
        fillers.copy_from_slice(&bytes[6..12]);
        let mut name = [0u8; PATCH_NAME_LENGTH];
        name.copy_from_slice(&bytes[NAME_OFFSET..NAME_OFFSET + PATCH_NAME_LENGTH]);

        Ok(Self {
            header,
            mode: bytes[4],
            internal_program: InternalProgram::new(bytes[5])?,
            fillers,
            name,
            osc1: Osc::decode(&bytes[OSC1_OFFSET..OSC1_OFFSET + OSC_BLOCK]),
            osc2: Osc::decode(&bytes[OSC2_OFFSET..OSC2_OFFSET + OSC_BLOCK]),
            osc_filter1: Filter::decode(&bytes[OSC_FILTER1_OFFSET..OSC_FILTER1_OFFSET + FILTER_BLOCK]),
            osc_filter2: Filter::decode(&bytes[OSC_FILTER2_OFFSET..OSC_FILTER2_OFFSET + FILTER_BLOCK]),
            noise_filter1: Filter::decode(&bytes[NOISE_FILTER1_OFFSET..NOISE_FILTER1_OFFSET + FILTER_BLOCK]),
            noise_filter2: Filter::decode(&bytes[NOISE_FILTER2_OFFSET..NOISE_FILTER2_OFFSET + FILTER_BLOCK]),
            anti_alias_nrpn: StoredNrpn::decode(&bytes[ANTI_ALIAS_OFFSET..ANTI_ALIAS_OFFSET + 3]),
            anti_alias_switch: bytes[149],
            anti_alias_cutoff: bytes[150],
            anti_alias_key_follow: bytes[151],
            noise_nrpn: StoredNrpn::decode(&bytes[NOISE_OFFSET..NOISE_OFFSET + 3]),
            noise_time: bytes[155],
            noise_breath: bytes[156],
            noise_level: bytes[157],
            misc_nrpn: StoredNrpn::decode(&bytes[MISC_OFFSET..MISC_OFFSET + 3]),
            bend_range: bytes[161],
            bend_step_mode: bytes[162],
            bite_vibrato: bytes[163],
            osc_filter_link: bytes[164],
            noise_filter_link: bytes[165],
            formant_filter: bytes[166],
            osc2_xfade: bytes[167],
            key_trigger: bytes[168],
            filler10: bytes[169],
            chorus_switch: bytes[170],
            amp_nrpn: StoredNrpn::decode(&bytes[AMP_OFFSET..AMP_OFFSET + 3]),
            bite_tremolo: bytes[174],
            amp_level: bytes[175],
            octave_level: bytes[176],
            chorus_nrpn: StoredNrpn::decode(&bytes[CHORUS_OFFSET..CHORUS_OFFSET + 3]),
            chorus_delay1: bytes[180],
            chorus_mod_lev1: bytes[181],
            chorus_wet_lev1: bytes[182],
            chorus_delay2: bytes[183],
            chorus_mod_lev2: bytes[184],
            chorus_wet_lev2: bytes[185],
            chorus_feedback: bytes[186],
            chorus_lfo_freq: bytes[187],
            chorus_dry_level: bytes[188],
            delay_nrpn: StoredNrpn::decode(&bytes[DELAY_OFFSET..DELAY_OFFSET + 3]),
            delay_time: bytes[192],
            delay_feedback: bytes[193],
            delay_damp: bytes[194],
            delay_level: bytes[195],
            delay_dry: bytes[196],
            reverb_nrpn: StoredNrpn::decode(&bytes[REVERB_OFFSET..REVERB_OFFSET + 3]),
            reverb_dry: bytes[200],
            reverb_level: bytes[201],
            reverb_density: bytes[202],
            reverb_time: bytes[203],
            reverb_damp: bytes[204],
            trailer: bytes[205],
        })
    }

    pub fn to_bytes(&self) -> [u8; PATCH_LENGTH] {
        let mut out = [0u8; PATCH_LENGTH];
        out[0..4].copy_from_slice(&self.header);
        out[4] = self.mode;
        out[5] = self.internal_program.get();
        out[6..12].copy_from_slice(&self.fillers);
        out[NAME_OFFSET..NAME_OFFSET + PATCH_NAME_LENGTH].copy_from_slice(&self.name);
        self.osc1.encode(&mut out[OSC1_OFFSET..OSC1_OFFSET + OSC_BLOCK]);
        self.osc2.encode(&mut out[OSC2_OFFSET..OSC2_OFFSET + OSC_BLOCK]);
        self.osc_filter1.encode(&mut out[OSC_FILTER1_OFFSET..OSC_FILTER1_OFFSET + FILTER_BLOCK]);
        self.osc_filter2.encode(&mut out[OSC_FILTER2_OFFSET..OSC_FILTER2_OFFSET + FILTER_BLOCK]);
        self.noise_filter1.encode(&mut out[NOISE_FILTER1_OFFSET..NOISE_FILTER1_OFFSET + FILTER_BLOCK]);
        self.noise_filter2.encode(&mut out[NOISE_FILTER2_OFFSET..NOISE_FILTER2_OFFSET + FILTER_BLOCK]);
        self.anti_alias_nrpn.encode(&mut out[ANTI_ALIAS_OFFSET..ANTI_ALIAS_OFFSET + NRPN_PREFIX]);
        out[149] = self.anti_alias_switch;
        out[150] = self.anti_alias_cutoff;
        out[151] = self.anti_alias_key_follow;
        self.noise_nrpn.encode(&mut out[NOISE_OFFSET..NOISE_OFFSET + NRPN_PREFIX]);
        out[155] = self.noise_time;
        out[156] = self.noise_breath;
        out[157] = self.noise_level;
        self.misc_nrpn.encode(&mut out[MISC_OFFSET..MISC_OFFSET + NRPN_PREFIX]);
        out[161] = self.bend_range;
        out[162] = self.bend_step_mode;
        out[163] = self.bite_vibrato;
        out[164] = self.osc_filter_link;
        out[165] = self.noise_filter_link;
        out[166] = self.formant_filter;
        out[167] = self.osc2_xfade;
        out[168] = self.key_trigger;
        out[169] = self.filler10;
        out[170] = self.chorus_switch;
        self.amp_nrpn.encode(&mut out[AMP_OFFSET..AMP_OFFSET + NRPN_PREFIX]);
        out[174] = self.bite_tremolo;
        out[175] = self.amp_level;
        out[176] = self.octave_level;
        self.chorus_nrpn.encode(&mut out[CHORUS_OFFSET..CHORUS_OFFSET + NRPN_PREFIX]);
        out[180] = self.chorus_delay1;
        out[181] = self.chorus_mod_lev1;
        out[182] = self.chorus_wet_lev1;
        out[183] = self.chorus_delay2;
        out[184] = self.chorus_mod_lev2;
        out[185] = self.chorus_wet_lev2;
        out[186] = self.chorus_feedback;
        out[187] = self.chorus_lfo_freq;
        out[188] = self.chorus_dry_level;
        self.delay_nrpn.encode(&mut out[DELAY_OFFSET..DELAY_OFFSET + NRPN_PREFIX]);
        out[192] = self.delay_time;
        out[193] = self.delay_feedback;
        out[194] = self.delay_damp;
        out[195] = self.delay_level;
        out[196] = self.delay_dry;
        self.reverb_nrpn.encode(&mut out[REVERB_OFFSET..REVERB_OFFSET + NRPN_PREFIX]);
        out[200] = self.reverb_dry;
        out[201] = self.reverb_level;
        out[202] = self.reverb_density;
        out[203] = self.reverb_time;
        out[204] = self.reverb_damp;
        out[205] = self.trailer;
        out
    }

    pub fn name_string(&self) -> String {
        let raw = std::str::from_utf8(&self.name).unwrap_or("");
        raw.trim_end().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn factory_first_patch() -> Option<Vec<u8>> {
        crate::test_support::factory("000_singing_saw.syx")
    }

    #[test]
    fn singing_saw_round_trips_and_has_expected_name() {
        let Some(bytes) = factory_first_patch() else {
            return;
        };
        let patch = EwiPatch::from_bytes(&bytes).unwrap();
        assert_eq!(patch.name_string(), "Singing Saw");
        assert_eq!(patch.internal_program.get(), 0);
        assert_eq!(patch.mode, MODE_STORE);
        assert_eq!(patch.to_bytes().as_slice(), bytes.as_slice());
        assert_eq!(patch.osc1.nrpn, StoredNrpn::new(0x40, 0x12, 0x00));
        assert_eq!(patch.reverb_nrpn, StoredNrpn::new(0x72, 0x05, 0x00));
    }

    #[test]
    fn self_made_patch_round_trips() {
        let patch = crate::test_support::test_patch();
        assert_eq!(patch.name_string(), "DigiWinds Test Saw");
        assert_eq!(EwiPatch::from_bytes(&patch.to_bytes()).unwrap(), patch);
    }

    #[test]
    fn rejects_wrong_length() {
        assert!(matches!(EwiPatch::from_bytes(&[0xF0, 0x47, 0x64]), Err(Error::Truncated { .. })));
    }
}
