//! What a synth sound is made of: up to four layers, the modulation that lets the player shape them,
//! and what they go through together. Plain values in real units.

/// Defines a choice and the names it has in documents.
macro_rules! choice {
    ($(#[$doc:meta])* $name:ident { $($(#[$vdoc:meta])* $variant:ident = $text:literal,)+ }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name { $($(#[$vdoc])* $variant),+ }

        impl $name {
            pub const NAMES: &'static [&'static str] = &[$($text),+];
            const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub fn index(self) -> usize {
                self as usize
            }

            /// The choice at `index`; the last one beyond the end.
            pub fn from_index(index: usize) -> Self {
                Self::ALL[index.min(Self::ALL.len() - 1)]
            }
        }
    };
}

choice! {
    /// What a layer sounds with.
    Kind {
        Off = "off",
        /// Saw, pulse, triangle and sine in any mixture; `sync_semitones` above 0 syncs it.
        Wave = "wave",
        /// A sine whose phase another one moves: reeds, bells, electric pianos.
        Fm = "fm",
        /// Modified FM: `index` only ever adds overtones, evenly, as blowing harder does.
        Glow = "glow",
        Noise = "noise",
    }
}

choice! {
    /// A layer's filter. The ladders saturate in every stage, the others are clean.
    Filter {
        Off = "off",
        Ladder24 = "ladder24",
        Ladder12 = "ladder12",
        LowPass = "lowpass",
        BandPass = "bandpass",
        HighPass = "highpass",
    }
}

choice! {
    LfoShape {
        Sine = "sine",
        Triangle = "triangle",
        Saw = "saw",
        Square = "square",
        /// Smooth and never the same twice.
        Wander = "wander",
        /// A new value every period.
        Steps = "steps",
    }
}

choice! {
    /// What the player does, and what moves by itself.
    Source {
        None = "none",
        /// Pressure, 0..1.
        Breath = "breath",
        /// How suddenly the breath rises, 0..1: an accent within a note.
        Push = "push",
        /// Tonguing of this note, 0 (started with the breath) .. 1 (tongued).
        Tongue = "tongue",
        /// 1 at a slur, gone after `slur_ms`.
        Slur = "slur",
        /// The same, times the octaves jumped; negative downwards.
        Leap = "leap",
        /// Bite or thumb lever, -1..1.
        Bend = "bend",
        /// The quick part of the bend in semitones, -1..1.
        Vibrato = "vibrato",
        /// How wide that vibrato is, 0..1.
        VibratoDepth = "vibrato_depth",
        /// Modulation wheel or thumb pad, 0..1.
        Modulation = "modulation",
        /// Aftertouch, 0..1.
        Pressure = "pressure",
        /// Octaves above middle C.
        Key = "key",
        Env1 = "env1",
        Env2 = "env2",
        Lfo1 = "lfo1",
        Lfo2 = "lfo2",
        /// Another value for every attack, -1..1.
        Random = "random",
    }
}

pub const SOURCES: usize = Source::ALL.len();
pub const LAYERS: usize = 4;
pub const ROUTES: usize = 24;

/// What a route can move in a layer, in the order of [`LAYER_TARGETS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InLayer {
    Level,
    Pitch,
    Cutoff,
    Resonance,
    Drive,
    Highpass,
    Saw,
    Pulse,
    Triangle,
    Sine,
    Width,
    Detune,
    Index,
    Sync,
    Pan,
}

/// What a route can move in the whole sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InSound {
    /// 0 is no target.
    Level = 1,
    Pitch,
    Morph,
    Drive,
    Bias,
    Lfo1Rate,
    Lfo2Rate,
    Chorus,
    Delay,
    Hall,
}

pub(super) const SOUND_TARGETS: usize = InSound::Hall as usize + 1;
pub(super) const LAYER_TARGETS: usize = InLayer::Pan as usize + 1;

macro_rules! targets {
    ($($sound:literal),+; $($layer:literal),+) => {
        &[$($sound),+, $(
            concat!($layer, ".level"),
            concat!($layer, ".pitch"),
            concat!($layer, ".cutoff"),
            concat!($layer, ".resonance"),
            concat!($layer, ".drive"),
            concat!($layer, ".highpass"),
            concat!($layer, ".saw"),
            concat!($layer, ".pulse"),
            concat!($layer, ".triangle"),
            concat!($layer, ".sine"),
            concat!($layer, ".width"),
            concat!($layer, ".detune"),
            concat!($layer, ".index"),
            concat!($layer, ".sync"),
            concat!($layer, ".pan")
        ),+]
    };
}

/// Where a route leads: an index into [`Target::NAMES`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target(u8);

impl Target {
    pub const NONE: Self = Self(0);
    /// `layers.…` is the same thing in every layer.
    pub const NAMES: &'static [&'static str] = targets!(
        "none", "level", "pitch", "morph", "drive", "bias", "lfo1.rate", "lfo2.rate", "chorus", "delay", "hall";
        "layers", "layer1", "layer2", "layer3", "layer4"
    );

    pub fn index(self) -> usize {
        usize::from(self.0)
    }

    pub fn from_index(index: usize) -> Self {
        Self(index.min(Self::NAMES.len() - 1) as u8)
    }

    /// The target in the whole sound, or the layers (`None`: all) and what moves in them.
    pub(super) fn place(self) -> Place {
        match self.index().checked_sub(SOUND_TARGETS) {
            None => Place::Sound(self.index()),
            Some(i) => Place::Layer((i / LAYER_TARGETS).checked_sub(1), i % LAYER_TARGETS),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    Sound(usize),
    Layer(Option<usize>, usize),
}

/// `amount` × source, added to the target. The source is bent by `curve` (an exponent), starts at
/// `threshold`, and is multiplied by `via`, another source.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Route {
    pub from: Source,
    pub via: Source,
    pub to: Target,
    pub amount: f32,
    pub curve: f32,
    pub threshold: f32,
}

impl Route {
    pub const NONE: Self =
        Self { from: Source::None, via: Source::None, to: Target::NONE, amount: 0.0, curve: 1.0, threshold: 0.0 };

    pub fn is_used(&self) -> bool {
        self.from != Source::None && self.to != Target::NONE
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layer {
    pub kind: Kind,
    /// Level before modulation, 1 = full.
    pub level: f32,
    /// -1 left .. 1 right.
    pub pan: f32,
    pub semitones: f32,
    pub cents: f32,
    pub saw: f32,
    pub pulse: f32,
    pub triangle: f32,
    pub sine: f32,
    pub width: f32,
    /// Copies of the oscillator, their outermost detuning and how far apart they stand.
    pub voices: u8,
    pub detune_cents: f32,
    pub spread: f32,
    /// Level of the copies against the one in the middle.
    pub blend: f32,
    /// Pitch of the synced oscillator above the one that resets it; 0 = no sync.
    pub sync_semitones: f32,
    /// Modulator against carrier frequency.
    pub fm_ratio: f32,
    pub fm_index: f32,
    pub fm_feedback: f32,
    pub filter: Filter,
    /// Cutoff at middle C.
    pub cutoff_hz: f32,
    /// How far the cutoff follows the key, 1 = fully.
    pub key_track: f32,
    /// 0..1; the ladders sing by themselves from about 0.95.
    pub resonance: f32,
    pub filter_drive_db: f32,
    /// A gentle highpass after the filter; 0 = none.
    pub highpass_hz: f32,
}

impl Layer {
    pub const OFF: Self = Self {
        kind: Kind::Off,
        level: 0.0,
        pan: 0.0,
        semitones: 0.0,
        cents: 0.0,
        saw: 1.0,
        pulse: 0.0,
        triangle: 0.0,
        sine: 0.0,
        width: 0.5,
        voices: 1,
        detune_cents: 0.0,
        spread: 0.0,
        blend: 1.0,
        sync_semitones: 0.0,
        fm_ratio: 1.0,
        fm_index: 0.0,
        fm_feedback: 0.0,
        filter: Filter::Off,
        cutoff_hz: 2000.0,
        key_track: 0.5,
        resonance: 0.0,
        filter_drive_db: 0.0,
        highpass_hz: 0.0,
    };
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Envelope {
    pub attack_ms: f32,
    pub decay_ms: f32,
    pub sustain: f32,
    pub release_ms: f32,
    /// How much its height depends on the tonguing.
    pub tongue: f32,
    /// How high a slur lifts it again.
    pub slur: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lfo {
    pub shape: LfoShape,
    pub rate_hz: f32,
    /// Silence and then fade-in after an attack.
    pub delay_ms: f32,
    pub fade_ms: f32,
}

/// A resonance of the body. `morph` moves it from `hz` to `to_hz`: a vowel, a hand in a bell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Peak {
    pub hz: f32,
    pub to_hz: f32,
    pub db: f32,
    pub octaves: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SynthProfile {
    pub layers: [Layer; LAYERS],
    pub routes: [Route; ROUTES],

    // How it follows the player.
    pub bend_range: f32,
    /// Level = breath to this power.
    pub loudness_exp: f32,
    /// How fast the level follows rising and falling breath; the second is also the release.
    pub attack_ms: f32,
    pub release_ms: f32,
    /// Slurs: glide, extra glide per octave, and the dip in level of a step and of an octave.
    pub glide_ms: f32,
    pub leap_glide_ms: f32,
    pub slur_ms: f32,
    pub slur_dip: f32,
    pub leap_dip: f32,
    /// A tongued note starts this far off and slides in.
    pub scoop_cents: f32,
    pub scoop_ms: f32,
    /// Slow wavering of each layer.
    pub drift_cents: f32,
    pub drift_db: f32,

    pub env: [Envelope; 2],
    pub lfo: [Lfo; 2],

    // What the layers go through together.
    pub body: [Peak; 3],
    pub morph: f32,
    pub drive_db: f32,
    /// Lopsided drive adds even harmonics.
    pub bias: f32,
    pub gain: f32,

    pub chorus_mix: f32,
    pub chorus_hz: f32,
    pub chorus_ms: f32,
    pub delay_mix: f32,
    pub delay_ms: f32,
    pub delay_feedback: f32,
    pub delay_damp_hz: f32,
    pub ping_pong: f32,
    pub hall_mix: f32,
    pub hall_s: f32,
    pub hall_damp_hz: f32,
}

const ENV: Envelope =
    Envelope { attack_ms: 2.0, decay_ms: 150.0, sustain: 0.0, release_ms: 80.0, tongue: 1.0, slur: 0.0 };
const LFO: Lfo = Lfo { shape: LfoShape::Sine, rate_hz: 5.0, delay_ms: 0.0, fade_ms: 0.0 };
const PEAK: Peak = Peak { hz: 1000.0, to_hz: 1000.0, db: 0.0, octaves: 1.0 };

impl SynthProfile {
    /// One saw through a ladder that the breath opens: what a new sound starts from.
    pub const INIT: Self = {
        let mut layers = [Layer::OFF; LAYERS];
        layers[0] = Layer { kind: Kind::Wave, level: 0.8, filter: Filter::Ladder24, cutoff_hz: 350.0, ..Layer::OFF };
        let mut routes = [Route::NONE; ROUTES];
        // 28 = "layer1.cutoff", which a test checks.
        routes[0] = Route { from: Source::Breath, to: Target(28), amount: 4.0, ..Route::NONE };
        Self {
            layers,
            routes,
            bend_range: 2.0,
            loudness_exp: 1.3,
            attack_ms: 8.0,
            release_ms: 60.0,
            glide_ms: 12.0,
            leap_glide_ms: 0.0,
            slur_ms: 25.0,
            slur_dip: 0.1,
            leap_dip: 0.1,
            scoop_cents: 0.0,
            scoop_ms: 40.0,
            drift_cents: 2.0,
            drift_db: 0.2,
            env: [ENV; 2],
            lfo: [LFO; 2],
            body: [PEAK; 3],
            morph: 0.0,
            drive_db: 0.0,
            bias: 0.0,
            gain: 1.0,
            chorus_mix: 0.0,
            chorus_hz: 0.6,
            chorus_ms: 2.5,
            delay_mix: 0.0,
            delay_ms: 380.0,
            delay_feedback: 0.3,
            delay_damp_hz: 3500.0,
            ping_pong: 0.0,
            hall_mix: 0.15,
            hall_s: 1.6,
            hall_damp_hz: 5000.0,
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_names_match_what_they_move() {
        let of = |name: &str| Target::from_index(Target::NAMES.iter().position(|n| *n == name).unwrap());
        assert_eq!(Target::NAMES.len(), SOUND_TARGETS + (LAYERS + 1) * LAYER_TARGETS);
        assert_eq!(of("hall").place(), Place::Sound(InSound::Hall as usize));
        assert_eq!(of("morph").place(), Place::Sound(InSound::Morph as usize));
        assert_eq!(of("layers.level").place(), Place::Layer(None, InLayer::Level as usize));
        assert_eq!(of("layer4.pan").place(), Place::Layer(Some(3), InLayer::Pan as usize));
        assert_eq!(of("layer2.sync").place(), Place::Layer(Some(1), InLayer::Sync as usize));
        assert_eq!(SynthProfile::INIT.routes[0].to, of("layer1.cutoff"));
    }

    #[test]
    fn a_choice_keeps_its_name() {
        assert_eq!(Source::NAMES[Source::VibratoDepth.index()], "vibrato_depth");
        assert_eq!(Source::from_index(Source::Random.index()), Source::Random);
        assert_eq!(Kind::from_index(99), Kind::Noise);
    }
}
