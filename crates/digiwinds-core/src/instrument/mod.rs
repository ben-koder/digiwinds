//! Playable instruments: five engines (the EWI emulation, spectral, waveguide, hybrid and synth).
//!
//! Every model implements [`Instrument`]: raw EWI MIDI in, audio out. [`Rig`] selects engine and
//! instrument by id and plays them by MIDI, for offline tools and tests. The instrument choice is
//! shared by the modelled engines, so switching engine A/Bs the same instrument.

pub mod articulation;
pub mod hybrid;
pub mod profile;
pub mod room;
pub mod spectral;
pub mod synth;
pub mod waveguide;

pub use articulation::{Articulation, Articulator, Phase};
pub use hybrid::{
    all_hybrid_profiles, hybrid_profile_by_id, HybridInstrument, HybridProfile, DW_ALTO_CRY, DW_AMBER_DUDUK,
    DW_BARI_GROWL, DW_GYPSY_VIOLIN, DW_HYBRID_PROFILES, DW_MIDNIGHT_SAX, DW_NORDIC_HORN,
};
pub use profile::{
    all_profiles, profile_by_id, Formant, Profile, ALTO_SAX, BASSOON, CLARINET, CLASSIC, DW_ALP_HORN,
    DW_CELTIC_WHISTLE, DW_DUDUK, DW_ERHU, DW_GLASS_ARMONICA, DW_MUTED_TRUMPET, DW_SOLO_CELLO, DW_SPECTRAL_PROFILES,
    DW_VOX_CASTRATO, FLUTE, OBOE, PROFILES, TENOR_SAX, TRUMPET,
};
pub use room::Room;
pub use spectral::SpectralInstrument;
pub use synth::{SynthInstrument, SynthProfile};
pub use waveguide::{
    all_wg_profiles, wg_profile_by_id, WaveguideInstrument, WgProfile, DW_WG_BASS_CLARINET, DW_WG_BOWED_VIOLA,
    DW_WG_ENGLISH_HORN, DW_WG_MUTED_BRASS, DW_WG_PANPIPE, DW_WG_PROFILES, DW_WG_SHAKUHACHI, DW_WG_SLIDE_FLUGEL,
    DW_WG_SOPRANO_SAX, WG_PROFILES,
};

use crate::ewi::patch::EwiPatch;
use crate::perform::MidiAdapter;
use crate::render::{Model, Renderer, Voice};
use crate::synth::{ewi_preset_by_id, ControllerConfig, Engine, FxParams, SynthExt};

/// Instrument id of the EWI4000s emulation (plays the loaded hardware patch).
pub const EWI_ID: &str = "ewi";

pub trait Instrument {
    fn midi(&mut self, status: u8, d1: u8, d2: u8);
    /// Overwrites `out`.
    fn render(&mut self, out: &mut [f32]);
    /// Overwrites both; mono instruments duplicate. `left` and `right` have the same length.
    fn render_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        self.render(left);
        right.copy_from_slice(left);
    }
    /// Silence everything; keep calibration (breath zero).
    fn reset(&mut self);
    fn set_breath_floor(&mut self, floor: u8);
}

/// The hardware emulation (plus optional DigiWinds synth extensions) and the patch it plays.
#[derive(Debug, Clone)]
pub struct EwiInstrument {
    pub engine: Engine,
    pub patch: Option<EwiPatch>,
    pub ext: SynthExt,
    pub preset_id: Option<&'static str>,
}

impl Instrument for EwiInstrument {
    fn midi(&mut self, status: u8, d1: u8, d2: u8) {
        self.engine.midi(status, d1, d2);
    }

    fn render(&mut self, out: &mut [f32]) {
        match &self.patch {
            Some(patch) if self.ext.is_hardware_only() => self.engine.render(patch, out),
            Some(patch) => {
                for chunk in out.chunks_mut(crate::synth::CONTROL_FRAMES) {
                    let mut right = [0.0f32; crate::synth::CONTROL_FRAMES];
                    let r = &mut right[..chunk.len()];
                    self.engine.render_stereo(patch, &self.ext, chunk, r);
                    for (l, rv) in chunk.iter_mut().zip(r.iter()) {
                        *l = 0.5 * (*l + *rv);
                    }
                }
            }
            None => out.fill(0.0),
        }
    }

    fn render_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        match &self.patch {
            Some(patch) => self.engine.render_stereo(patch, &self.ext, left, right),
            None => {
                left.fill(0.0);
                right.fill(0.0);
            }
        }
    }

    fn reset(&mut self) {
        self.engine.reset();
    }

    fn set_breath_floor(&mut self, floor: u8) {
        self.engine.perf.set_breath_floor(floor);
    }
}

impl Instrument for SpectralInstrument {
    fn midi(&mut self, status: u8, d1: u8, d2: u8) {
        self.perf.midi(status, d1, d2);
    }

    fn render(&mut self, out: &mut [f32]) {
        SpectralInstrument::render(self, out);
    }

    fn render_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        SpectralInstrument::render_stereo(self, left, right);
    }

    fn reset(&mut self) {
        SpectralInstrument::reset(self);
    }

    fn set_breath_floor(&mut self, floor: u8) {
        self.perf.set_breath_floor(floor);
    }
}

impl Instrument for WaveguideInstrument {
    fn midi(&mut self, status: u8, d1: u8, d2: u8) {
        self.perf.midi(status, d1, d2);
    }

    fn render(&mut self, out: &mut [f32]) {
        WaveguideInstrument::render(self, out);
    }

    fn render_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        WaveguideInstrument::render_stereo(self, left, right);
    }

    fn reset(&mut self) {
        WaveguideInstrument::reset(self);
    }

    fn set_breath_floor(&mut self, floor: u8) {
        self.perf.set_breath_floor(floor);
    }
}

impl Instrument for HybridInstrument {
    fn midi(&mut self, status: u8, d1: u8, d2: u8) {
        HybridInstrument::midi(self, status, d1, d2);
    }

    fn render(&mut self, out: &mut [f32]) {
        HybridInstrument::render(self, out);
    }

    fn render_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        HybridInstrument::render_stereo(self, left, right);
    }

    fn reset(&mut self) {
        HybridInstrument::reset(self);
    }

    fn set_breath_floor(&mut self, floor: u8) {
        HybridInstrument::set_breath_floor(self, floor);
    }
}

/// How the sound is made. The instrument (sax, flute, …) is chosen separately.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EngineKind {
    /// The EWI4000s synth emulation, playing the loaded hardware patch (plus `[DW+]` synth presets).
    Ewi,
    /// Harmonics + noise from acoustic rules fitted to recordings.
    Spectral,
    /// Physical model: exciter + delay-line bore.
    Waveguide,
    /// Physical waveguide transients/loop fused with a dynamic 3D spectral body, subtone & reed bark.
    Hybrid,
    /// Layers of oscillators and filters, shaped by the player.
    Synth,
}

impl EngineKind {
    pub const COUNT: usize = 5;
    pub const ALL: [EngineKind; Self::COUNT] =
        [EngineKind::Ewi, EngineKind::Spectral, EngineKind::Waveguide, EngineKind::Hybrid, EngineKind::Synth];

    pub fn id(self) -> &'static str {
        match self {
            EngineKind::Ewi => EWI_ID,
            EngineKind::Spectral => "spectral",
            EngineKind::Waveguide => "waveguide",
            EngineKind::Hybrid => "hybrid",
            EngineKind::Synth => "synth",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            EngineKind::Ewi => "EWI4000s emulation",
            EngineKind::Spectral => "Spectral",
            EngineKind::Waveguide => "Waveguide",
            EngineKind::Hybrid => "Hybrid",
            EngineKind::Synth => "Synth",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.id() == id)
    }
}

/// Ideal audition MIDI note for any known instrument id across all engines.
pub fn ref_note_for_id(id: &str) -> Option<u8> {
    profile_by_id(id)
        .map(|p| p.ref_note as u8)
        .or_else(|| wg_profile_by_id(id).map(|p| p.ref_note as u8))
        .or_else(|| hybrid_profile_by_id(id).map(|p| p.sp.ref_note as u8))
        .or_else(|| ewi_preset_by_id(id).map(|p| p.ref_note))
}

/// Parsed selection id: `ewi`, `spectral`, `waveguide`, `hybrid`, an instrument id (`flute`,
/// `dw-midnight-sax`, `dw-duduk`, `dw-shakuhachi`, `dw-lyric-reed`), or `<engine>:<instrument>`.
/// `None` for anything unknown.
pub fn parse_selection(id: &str) -> Option<(Option<EngineKind>, Option<&'static str>)> {
    match id.split_once(':') {
        Some((engine_str, inst)) => {
            let engine = EngineKind::from_id(engine_str)?;
            let resolved = match engine {
                EngineKind::Ewi => ewi_preset_by_id(inst).map(|p| p.id),
                EngineKind::Spectral => profile_by_id(inst).map(|p| p.id),
                EngineKind::Waveguide => profile_by_id(inst)
                    .filter(|p| wg_profile_by_id(p.id).is_some())
                    .map(|p| p.id)
                    .or_else(|| wg_profile_by_id(inst).map(|p| p.id)),
                EngineKind::Hybrid => profile_by_id(inst)
                    .filter(|p| hybrid_profile_by_id(p.id).is_some())
                    .map(|p| p.id)
                    .or_else(|| hybrid_profile_by_id(inst).map(|p| p.id)),
                // Its sounds are documents only.
                EngineKind::Synth => None,
            }?;
            Some((Some(engine), Some(resolved)))
        }
        None => match EngineKind::from_id(id) {
            Some(engine) => Some((Some(engine), None)),
            None => {
                if let Some(p) = profile_by_id(id) {
                    let implied = if wg_profile_by_id(p.id).is_none() && p.id.starts_with("dw-") {
                        Some(EngineKind::Spectral)
                    } else {
                        None
                    };
                    Some((implied, Some(p.id)))
                } else if let Some(hyb) = hybrid_profile_by_id(id) {
                    Some((Some(EngineKind::Hybrid), Some(hyb.id)))
                } else if let Some(wg) = wg_profile_by_id(id) {
                    Some((Some(EngineKind::Waveguide), Some(wg.id)))
                } else if let Some(pre) = ewi_preset_by_id(id) {
                    Some((Some(EngineKind::Ewi), Some(pre.id)))
                } else {
                    None
                }
            }
        },
    }
}

/// Selection by id and playing by MIDI, for offline tools and tests: a [`Renderer`] with one
/// MIDI adapter. The instrument choice is shared by the modelled engines, so switching engine
/// A/Bs the same instrument. Selecting allocates, so live hosts drive a [`Renderer`] themselves.
#[derive(Debug)]
pub struct Rig {
    renderer: Renderer,
    adapter: MidiAdapter,
    engine: EngineKind,
    spectral: &'static Profile,
    waveguide: &'static WgProfile,
    hybrid: &'static HybridProfile,
    patch: Option<Box<EwiPatch>>,
    ext: SynthExt,
    preset_id: Option<&'static str>,
}

impl Rig {
    pub fn new(sample_rate: f32) -> Self {
        let model = Model::Ewi { patch: None, ext: SynthExt::NONE };
        Self {
            renderer: Renderer::new(sample_rate, Voice::prepare(&model, sample_rate)),
            adapter: MidiAdapter::default(),
            engine: EngineKind::Ewi,
            spectral: &TENOR_SAX,
            waveguide: &waveguide::WG_TENOR_SAX,
            hybrid: &hybrid::DW_MIDNIGHT_SAX,
            patch: None,
            ext: SynthExt::NONE,
            preset_id: None,
        }
    }

    pub fn engine(&self) -> EngineKind {
        self.engine
    }

    pub fn renderer(&self) -> &Renderer {
        &self.renderer
    }

    /// The parameters of the selected sound.
    pub fn model(&self) -> Model {
        match self.engine {
            EngineKind::Ewi => Model::Ewi { patch: self.patch.clone(), ext: self.ext },
            EngineKind::Spectral => Model::Spectral(Box::new(*self.spectral)),
            EngineKind::Waveguide => Model::Waveguide(Box::new(*self.waveguide)),
            EngineKind::Hybrid => Model::Hybrid(Box::new(*self.hybrid)),
            EngineKind::Synth => Model::Synth(Box::new(SynthProfile::INIT)),
        }
    }

    /// The active instrument id (for EWI bank patches, returns the remembered modelled instrument
    /// so engine A/B keeps working; for `dw-*` EWI presets, returns that preset id).
    pub fn instrument(&self) -> &'static str {
        match self.engine {
            EngineKind::Ewi => self.preset_id.unwrap_or(self.spectral.id),
            EngineKind::Spectral => self.spectral.id,
            EngineKind::Waveguide => self.waveguide.id,
            EngineKind::Hybrid => self.hybrid.id,
            EngineKind::Synth => "init",
        }
    }

    /// Selection id in the form `parse_selection` reads: `ewi`, `ewi:dw-lyric-reed`, `flute`,
    /// `waveguide:flute`, `hybrid:dw-midnight-sax`.
    pub fn selection_id(&self) -> String {
        match self.engine {
            EngineKind::Ewi => match self.preset_id {
                Some(id) => format!("{EWI_ID}:{id}"),
                None => EWI_ID.into(),
            },
            EngineKind::Spectral => self.spectral.id.into(),
            EngineKind::Waveguide => format!("{}:{}", self.engine.id(), self.waveguide.id),
            EngineKind::Hybrid => format!("{}:{}", self.engine.id(), self.hybrid.id),
            EngineKind::Synth => self.engine.id().into(),
        }
    }

    /// Change engine and/or instrument. An instrument without an engine while the EWI emulation
    /// plays selects the appropriate engine. Returns false (nothing changes) for an unknown
    /// instrument id.
    pub fn select(&mut self, engine: Option<EngineKind>, instrument: Option<&str>) -> bool {
        let Some(inst_id) = instrument else {
            if let Some(e) = engine {
                self.engine = e;
                self.switch();
            }
            return true;
        };
        let sp = profile_by_id(inst_id);
        let wg = wg_profile_by_id(inst_id);
        let hyb = hybrid_profile_by_id(inst_id);
        let ewi_pre = ewi_preset_by_id(inst_id);
        let unknown = sp.is_none() && wg.is_none() && hyb.is_none() && ewi_pre.is_none();
        let missing = match engine {
            Some(EngineKind::Spectral) => sp.is_none(),
            Some(EngineKind::Waveguide) => wg.is_none(),
            Some(EngineKind::Hybrid) => hyb.is_none(),
            Some(EngineKind::Synth) => true,
            _ => false,
        };
        if unknown || missing {
            return false;
        }
        if let Some(pre) = ewi_pre {
            self.patch = Some(Box::new(pre.patch.clone()));
            self.ext = pre.ext;
            self.preset_id = Some(pre.id);
        } else if engine == Some(EngineKind::Ewi) {
            self.preset_id = None;
            self.ext = SynthExt::NONE;
        }
        self.spectral = sp.unwrap_or(self.spectral);
        self.waveguide = wg.unwrap_or(self.waveguide);
        self.hybrid = hyb.unwrap_or(self.hybrid);
        self.engine = match engine {
            Some(e) => e,
            None if ewi_pre.is_some() => EngineKind::Ewi,
            None if sp.is_none() && wg.is_none() && hyb.is_some() => EngineKind::Hybrid,
            None if sp.is_none() && wg.is_some() => EngineKind::Waveguide,
            None if wg.is_none() && sp.is_some() => EngineKind::Spectral,
            None if self.engine == EngineKind::Ewi => EngineKind::Spectral,
            None => self.engine,
        };
        self.switch();
        true
    }

    /// See [`parse_selection`]. Returns false for an unknown id (nothing changes).
    pub fn select_id(&mut self, id: &str) -> bool {
        match parse_selection(id) {
            Some((engine, instrument)) => self.select(engine, instrument),
            None => false,
        }
    }

    pub fn load_patch(&mut self, patch: EwiPatch) {
        self.patch = Some(Box::new(patch));
        self.ext = SynthExt::NONE;
        self.preset_id = None;
        if self.engine == EngineKind::Ewi {
            self.switch();
        }
    }

    /// Aligns the control grid with the next rendered frame, after the stream was restarted.
    pub fn restart_grid(&mut self) {
        self.renderer.restart_grid();
    }

    pub fn set_octave(&mut self, on: bool) {
        self.renderer.set_octave(on);
    }

    pub fn set_fx(&mut self, params: FxParams) {
        self.renderer.set_fx(params);
    }

    pub fn fx(&self) -> FxParams {
        self.renderer.fx()
    }

    pub fn set_controller(&mut self, cfg: ControllerConfig) {
        let renderer = &mut self.renderer;
        self.adapter.set_config(cfg, |v| renderer.apply(v));
    }

    pub fn controller(&self) -> ControllerConfig {
        self.adapter.config()
    }

    /// Plays `model` instead of the selection's parameters until the next selection.
    pub fn override_model(&mut self, model: Model) {
        let voice = Voice::prepare(&model, self.renderer.sample_rate());
        self.renderer.switch_now(voice);
    }

    fn switch(&mut self) {
        let voice = Voice::prepare(&self.model(), self.renderer.sample_rate());
        self.renderer.switch_now(voice);
        // Offline callers expect a selection to start from a blank part.
        self.renderer.reset_part();
        let renderer = &mut self.renderer;
        self.adapter.reset(|v| renderer.apply(v));
    }
}

impl Instrument for Rig {
    fn midi(&mut self, status: u8, d1: u8, d2: u8) {
        let renderer = &mut self.renderer;
        self.adapter.decode(status, d1, d2, |v| renderer.apply(v));
    }

    /// Mono: the average of the stereo output.
    fn render(&mut self, out: &mut [f32]) {
        for sample in out.iter_mut() {
            let [l, r] = self.renderer.next_frame();
            *sample = 0.5 * (l + r);
        }
    }

    fn render_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        self.renderer.render(left, right);
    }

    fn reset(&mut self) {
        self.renderer.panic();
        let renderer = &mut self.renderer;
        self.adapter.reset(|v| renderer.apply(v));
    }

    fn set_breath_floor(&mut self, floor: u8) {
        self.adapter.set_breath_floor(floor);
    }
}

#[cfg(test)]
mod tests;
