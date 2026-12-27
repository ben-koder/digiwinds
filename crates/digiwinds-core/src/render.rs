//! The one render implementation: a part, the voice playing it, effects and the output guard,
//! advanced in whole control ticks. Live and offline hosts both drive [`Renderer`], so the audio
//! depends on the events and their frames, never on how the host slices time.

use crate::ewi::patch::EwiPatch;
use crate::instrument::{EngineKind, HybridInstrument, HybridProfile, Profile, SpectralInstrument};
use crate::instrument::{SynthInstrument, SynthProfile, WaveguideInstrument, WgProfile};
use crate::perform::{Control, Part, Tuning, Value};
use crate::synth::{Engine, FxMode, FxParams, FxRack, SynthExt, CONTROL_FRAMES};

/// De-click decay (~5 ms) for the last sample held before a switch of sound.
const SWITCH_TAIL_S: f32 = 0.005;
/// "At rest": no key held and breath below this (0..1) for this long.
const REST_BREATH: f32 = 0.05;
const REST_S: f32 = 0.05;

/// The parameters of one sound, by engine. Plain values: nothing refers to compiled-in data.
#[derive(Debug, Clone, PartialEq)]
pub enum Model {
    Ewi { patch: Option<Box<EwiPatch>>, ext: SynthExt },
    Spectral(Box<Profile>),
    Waveguide(Box<WgProfile>),
    Hybrid(Box<HybridProfile>),
    Synth(Box<SynthProfile>),
}

impl Model {
    pub fn kind(&self) -> EngineKind {
        match self {
            Model::Ewi { .. } => EngineKind::Ewi,
            Model::Spectral(_) => EngineKind::Spectral,
            Model::Waveguide(_) => EngineKind::Waveguide,
            Model::Hybrid(_) => EngineKind::Hybrid,
            Model::Synth(_) => EngineKind::Synth,
        }
    }

    /// The sound's own bend range in semitones, used when the player set none.
    pub fn bend_range(&self) -> f32 {
        match self {
            Model::Ewi { patch: Some(p), .. } if p.bend_range > 0 => f32::from(p.bend_range),
            Model::Ewi { .. } => 2.0,
            Model::Spectral(p) => p.bend_range,
            Model::Waveguide(p) => p.bend_range,
            Model::Hybrid(p) => p.sp.bend_range,
            Model::Synth(p) => p.bend_range,
        }
    }
}

/// A prepared, stateful realization of a [`Model`] at one sample rate. Built off the audio
/// thread (it allocates) and dropped off it.
#[derive(Debug)]
pub struct Voice(Realization);

#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
enum Realization {
    Ewi { engine: Engine, patch: Option<Box<EwiPatch>>, ext: SynthExt },
    Spectral(SpectralInstrument),
    Waveguide(WaveguideInstrument),
    Hybrid(HybridInstrument),
    Synth(SynthInstrument),
}

impl Voice {
    pub fn prepare(model: &Model, sample_rate: f32) -> Box<Voice> {
        let sr = sample_rate.max(1.0);
        Box::new(Voice(match model {
            Model::Ewi { patch, ext } => Realization::Ewi { engine: Engine::new(sr), patch: patch.clone(), ext: *ext },
            Model::Spectral(p) => Realization::Spectral(SpectralInstrument::new(sr, p)),
            Model::Waveguide(p) => Realization::Waveguide(WaveguideInstrument::new(sr, p)),
            Model::Hybrid(p) => Realization::Hybrid(HybridInstrument::new(sr, p)),
            Model::Synth(p) => Realization::Synth(SynthInstrument::new(sr, p)),
        }))
    }

    pub fn kind(&self) -> EngineKind {
        match &self.0 {
            Realization::Ewi { .. } => EngineKind::Ewi,
            Realization::Spectral(_) => EngineKind::Spectral,
            Realization::Waveguide(_) => EngineKind::Waveguide,
            Realization::Hybrid(_) => EngineKind::Hybrid,
            Realization::Synth(_) => EngineKind::Synth,
        }
    }

    fn render_block(&mut self, ctl: &Control, left: &mut [f32], right: &mut [f32]) {
        match &mut self.0 {
            Realization::Ewi { engine, patch: Some(patch), ext } => engine.render_block(ctl, patch, ext, left, right),
            Realization::Ewi { patch: None, .. } => {
                left.fill(0.0);
                right.fill(0.0);
            }
            Realization::Spectral(i) => i.render_block(ctl, left, right),
            Realization::Waveguide(i) => i.render_block(ctl, left, right),
            Realization::Hybrid(i) => i.render_block(ctl, left, right),
            Realization::Synth(i) => i.render_block(ctl, left, right),
        }
    }

    /// Silences the voice and its tails without allocating.
    fn clear(&mut self) {
        match &mut self.0 {
            Realization::Ewi { engine, .. } => engine.clear(),
            Realization::Spectral(i) => i.clear(),
            Realization::Waveguide(i) => i.clear(),
            Realization::Hybrid(i) => i.clear(),
            Realization::Synth(i) => i.clear(),
        }
    }

    fn configure(&mut self, fx: &FxParams, octave: bool) {
        match &mut self.0 {
            Realization::Ewi { engine, .. } => {
                engine.bypass_fx = fx.mode != FxMode::Default;
                engine.params.octave = octave;
            }
            Realization::Synth(i) => i.bypass_fx = fx.mode != FxMode::Default,
            _ => {}
        }
    }
}

/// Renders one part. Everything here is real-time safe: voices arrive prepared and leave through
/// [`Renderer::take_retired`] or the return value of [`Renderer::switch_now`].
#[derive(Debug)]
pub struct Renderer {
    sample_rate: f32,
    part: Part,
    voice: Box<Voice>,
    fx_rack: FxRack,
    fx: FxParams,
    octave: bool,
    /// The control tick being handed out.
    block: [[f32; CONTROL_FRAMES]; 2],
    used: usize,
    /// Frames handed out since the start.
    frames: u64,
    last_out: [f32; 2],
    tail: [f32; 2],
    tail_decay: f32,
    staged: Option<Box<Voice>>,
    staged_at_rest: bool,
    retired: Option<Box<Voice>>,
    rest_ticks: u32,
    switches: u32,
    switched_at: u64,
    faults: u32,
}

impl Renderer {
    pub fn new(sample_rate: f32, mut voice: Box<Voice>) -> Self {
        let sr = sample_rate.max(1.0);
        let fx = FxParams::default();
        voice.configure(&fx, false);
        Self {
            sample_rate: sr,
            part: Part::default(),
            voice,
            fx_rack: FxRack::new(sr),
            fx,
            octave: false,
            block: [[0.0; CONTROL_FRAMES]; 2],
            used: CONTROL_FRAMES,
            frames: 0,
            last_out: [0.0; 2],
            tail: [0.0; 2],
            tail_decay: (-1.0 / (SWITCH_TAIL_S * sr)).exp(),
            staged: None,
            staged_at_rest: false,
            retired: None,
            rest_ticks: 0,
            switches: 0,
            switched_at: 0,
            faults: 0,
        }
    }

    pub fn sample_rate(&self) -> f32 {
        self.sample_rate
    }

    pub fn part(&self) -> &Part {
        &self.part
    }

    pub fn engine(&self) -> EngineKind {
        self.voice.kind()
    }

    /// Changes the part. Takes effect at the next control tick. A switch that is due happens
    /// first, so the new sound receives the value.
    pub fn apply(&mut self, value: Value) {
        self.commit_staged();
        self.part.apply(value);
    }

    /// Frame of the next control tick: where values applied now take effect.
    pub fn next_tick(&self) -> u64 {
        self.frames + (CONTROL_FRAMES - self.used) as u64
    }

    /// Frames handed out since the start.
    pub fn position(&self) -> u64 {
        self.frames
    }

    /// Performs a waiting switch now if it is due. The new voice sounds from the next tick.
    pub fn apply_due(&mut self) {
        self.commit_staged();
    }

    pub fn octave(&self) -> bool {
        self.octave
    }

    pub fn fx(&self) -> FxParams {
        self.fx
    }

    pub fn set_fx(&mut self, fx: FxParams) {
        let previous = self.fx.mode;
        self.fx = fx;
        self.voice.configure(&self.fx, self.octave);
        if previous != fx.mode && fx.mode != FxMode::Custom {
            self.fx_rack.reset();
        }
    }

    /// Takes effect at the next control tick, on a held note too.
    pub fn set_tuning(&mut self, tuning: Tuning) {
        self.part.set_tuning(tuning);
    }

    pub fn set_octave(&mut self, on: bool) {
        self.octave = on;
        self.voice.configure(&self.fx, on);
    }

    /// Replaces the sound at the next tick and returns the old voice. Held keys need a fresh
    /// press; breath and its history carry on, and the old output decays briefly.
    pub fn switch_now(&mut self, mut voice: Box<Voice>) -> Box<Voice> {
        voice.configure(&self.fx, self.octave);
        std::mem::swap(&mut self.voice, &mut voice);
        self.tail = [self.tail[0] + self.last_out[0], self.tail[1] + self.last_out[1]];
        self.last_out = [0.0; 2];
        self.part.drop_keys();
        self.switches += 1;
        self.switched_at = self.next_tick();
        voice
    }

    /// Starts afresh with `voice`: new part, empty effects and no tails, keeping the control
    /// grid. From the next tick on, the audio is that of a new renderer. Returns the old voice.
    pub fn restart_with(&mut self, mut voice: Box<Voice>) -> Box<Voice> {
        voice.configure(&self.fx, self.octave);
        std::mem::swap(&mut self.voice, &mut voice);
        self.fx_rack.reset();
        self.part.reset();
        self.last_out = [0.0; 2];
        self.tail = [0.0; 2];
        voice
    }

    /// Forgets keys, breath history and controller values, leaving voices and tails alone.
    pub fn reset_part(&mut self) {
        self.part.reset();
    }

    /// Hands over a prepared voice, to sound at the next tick or, with `at_rest`, once the
    /// player rests. A newer voice replaces a waiting one. Gives the voice back if the previous
    /// retired one has not been collected yet.
    pub fn stage(&mut self, voice: Box<Voice>, at_rest: bool) -> Result<(), Box<Voice>> {
        if self.retired.is_some() {
            return Err(voice);
        }
        self.retired = self.staged.replace(voice);
        self.staged_at_rest = at_rest;
        Ok(())
    }

    /// A staged voice is still waiting.
    pub fn switch_pending(&self) -> bool {
        self.staged.is_some()
    }

    /// Stops waiting for rest: the staged voice sounds at the next tick.
    pub fn switch_pending_now(&mut self) {
        self.staged_at_rest = false;
    }

    /// Drops a waiting switch; the voice comes back through [`Renderer::take_retired`].
    pub fn cancel_switch(&mut self) {
        if self.retired.is_none() {
            self.retired = self.staged.take();
        }
    }

    pub fn take_retired(&mut self) -> Option<Box<Voice>> {
        self.retired.take()
    }

    /// Switches of sound performed so far.
    pub fn switches(&self) -> u32 {
        self.switches
    }

    /// Frame at which the latest switch took effect.
    pub fn switched_at(&self) -> u64 {
        self.switched_at
    }

    /// Ticks muted because a voice produced a value that was not finite.
    pub fn faults(&self) -> u32 {
        self.faults
    }

    /// All sound off: clears keys, controllers, voices and tails. The player must play afresh.
    /// The control grid is kept.
    pub fn panic(&mut self) {
        self.voice.clear();
        self.fx_rack.reset();
        self.part.reset();
        self.block = [[0.0; CONTROL_FRAMES]; 2];
        self.last_out = [0.0; 2];
        self.tail = [0.0; 2];
    }

    /// Aligns the control grid with the next rendered frame, after the stream was restarted.
    pub fn restart_grid(&mut self) {
        self.used = CONTROL_FRAMES;
        self.frames = 0;
    }

    /// Overwrites `left` and `right`, which have the same length.
    pub fn render(&mut self, left: &mut [f32], right: &mut [f32]) {
        self.render_with(left, right, |_, _| {});
    }

    /// [`Renderer::render`], reporting each control tick (its frame and what the voice was
    /// given) as it is computed.
    pub fn render_with(&mut self, left: &mut [f32], right: &mut [f32], mut on_tick: impl FnMut(u64, &Control)) {
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            [*l, *r] = self.frame(&mut on_tick);
        }
    }

    pub fn next_frame(&mut self) -> [f32; 2] {
        self.frame(&mut |_, _| {})
    }

    fn frame(&mut self, on_tick: &mut impl FnMut(u64, &Control)) -> [f32; 2] {
        if self.used == CONTROL_FRAMES {
            let ctl = self.tick();
            on_tick(self.frames, &ctl);
            self.used = 0;
        }
        let frame = [self.block[0][self.used], self.block[1][self.used]];
        self.used += 1;
        self.frames += 1;
        frame
    }

    fn quiet(&self) -> bool {
        !self.part.gate && self.part.breath < REST_BREATH
    }

    fn commit_staged(&mut self) {
        let rested = self.quiet() && self.rest_ticks as f32 * CONTROL_FRAMES as f32 >= REST_S * self.sample_rate;
        if self.retired.is_none() && (!self.staged_at_rest || rested) {
            if let Some(voice) = self.staged.take() {
                self.retired = Some(self.switch_now(voice));
            }
        }
    }

    fn tick(&mut self) -> Control {
        self.rest_ticks = if self.quiet() { self.rest_ticks.saturating_add(1) } else { 0 };
        self.commit_staged();
        let ctl = self.part.tick(CONTROL_FRAMES as f32 / self.sample_rate);
        let [mut left, mut right] = [[0.0f32; CONTROL_FRAMES]; 2];
        self.voice.render_block(&ctl, &mut left, &mut right);
        if self.fx.mode == FxMode::Custom {
            self.fx_rack.process_stereo(&mut left, &mut right, &self.fx);
        }
        if left.iter().chain(&right).any(|s| !s.is_finite()) {
            // Never let an unstable model reach the mix: mute it and start it afresh.
            self.voice.clear();
            self.fx_rack.reset();
            (left, right) = ([0.0; CONTROL_FRAMES], [0.0; CONTROL_FRAMES]);
            self.faults += 1;
        }
        if self.tail[0].abs() > 1e-6 || self.tail[1].abs() > 1e-6 {
            let d = self.tail_decay;
            for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                self.tail[0] *= d;
                self.tail[1] *= d;
                *l = (*l + self.tail[0]).clamp(-1.0, 1.0);
                *r = (*r + self.tail[1]).clamp(-1.0, 1.0);
            }
            if self.tail[0].abs().max(self.tail[1].abs()) <= 1e-6 {
                self.tail = [0.0; 2];
            }
        }
        self.last_out = [left[CONTROL_FRAMES - 1], right[CONTROL_FRAMES - 1]];
        self.block = [left, right];
        ctl
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrument::{CLARINET, FLUTE};

    const SR: f32 = 48_000.0;

    fn voice(p: &Profile) -> Box<Voice> {
        Voice::prepare(&Model::Spectral(Box::new(*p)), SR)
    }

    fn play(r: &mut Renderer, key: u16) {
        r.apply(Value::Breath(0.7));
        r.apply(Value::KeyDown { key, pitch: f32::from(key), velocity: None });
    }

    fn peak(r: &mut Renderer, frames: usize) -> f32 {
        (0..frames).map(|_| r.next_frame()[0].abs()).fold(0.0, f32::max)
    }

    #[test]
    fn two_parts_keep_independent_state() {
        let (mut a, mut b) = (Renderer::new(SR, voice(&CLARINET)), Renderer::new(SR, voice(&FLUTE)));
        play(&mut a, 62);
        assert!(peak(&mut a, 4800) > 0.01);
        assert_eq!(peak(&mut b, 4800), 0.0);
        play(&mut b, 74);
        a.apply(Value::AllKeysUp);
        assert!(peak(&mut b, 4800) > 0.01);
        assert!(!a.part().gate && b.part().gate);
        assert_eq!((a.part().note(), b.part().note()), (62, 74));
    }

    #[test]
    fn a_switch_drops_the_note_keeps_the_breath_and_returns_the_old_voice() {
        let mut r = Renderer::new(SR, voice(&CLARINET));
        play(&mut r, 62);
        peak(&mut r, 4800);
        r.stage(voice(&FLUTE), false).unwrap();
        peak(&mut r, 16);
        assert!(r.take_retired().is_some());
        assert!(!r.part().gate);
        assert_eq!(r.part().breath, 0.7);
        peak(&mut r, 48_000);
        assert!(peak(&mut r, 480) < 0.01, "the old note must not come back");
    }

    #[test]
    fn switching_at_rest_waits_for_the_player_and_can_be_forced_or_cancelled() {
        let mut r = Renderer::new(SR, voice(&CLARINET));
        play(&mut r, 62);
        r.stage(voice(&FLUTE), true).unwrap();
        peak(&mut r, 24_000);
        assert!(r.switch_pending() && r.part().gate);
        r.apply(Value::AllKeysUp);
        peak(&mut r, 4800);
        assert!(r.switch_pending(), "breath is still up");
        r.apply(Value::Breath(0.0));
        peak(&mut r, 4800);
        assert!(!r.switch_pending() && r.take_retired().is_some());

        r.stage(voice(&CLARINET), true).unwrap();
        r.apply(Value::Breath(0.5));
        r.cancel_switch();
        assert!(!r.switch_pending() && r.take_retired().is_some());
        r.stage(voice(&CLARINET), true).unwrap();
        r.switch_pending_now();
        peak(&mut r, 16);
        assert!(!r.switch_pending());
    }

    #[test]
    fn a_full_retirement_slot_defers_rather_than_drops() {
        let mut r = Renderer::new(SR, voice(&CLARINET));
        r.stage(voice(&FLUTE), false).unwrap();
        peak(&mut r, 16);
        assert!(r.stage(voice(&CLARINET), false).is_err());
        r.take_retired();
        assert!(r.stage(voice(&CLARINET), false).is_ok());
    }

    #[test]
    fn panic_silences_at_once_and_requires_fresh_playing() {
        let mut r = Renderer::new(SR, voice(&CLARINET));
        play(&mut r, 62);
        peak(&mut r, 4800);
        r.panic();
        assert_eq!(peak(&mut r, 4800), 0.0);
        play(&mut r, 62);
        assert!(peak(&mut r, 4800) > 0.01);
    }
}
