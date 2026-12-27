//! Preview engine: MIDI in, mono voice (plus optional octave voice), FX out.
//!
//! Real-time safe: no allocation after `new`, bounded work per sample.

use crate::ewi::patch::EwiPatch;
use crate::perform::{Control, Value};

use super::breath::BreathSmoother;
use super::extended::SynthExt;
use super::fx::Fx;
use super::limiter::Limiter;
use super::perf::Performance;
use super::voice::{Voice, VoiceInput, CONTROL_FRAMES};

const GATE_ATTACK_S: f32 = 0.001;
const GATE_RELEASE_S: f32 = 0.008;
const SILENT: f32 = 1e-5;
const VIBRATO_SPLIT_HZ: f32 = 1.5;
const KNEE: f32 = 0.75;
const LIMIT: f32 = 0.9;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewParams {
    pub sample_rate: f32,
    pub octave: bool,
}

impl Default for PreviewParams {
    fn default() -> Self {
        Self { sample_rate: 48_000.0, octave: false }
    }
}

#[derive(Debug, Clone)]
pub struct Engine {
    pub params: PreviewParams,
    pub perf: Performance,
    /// Skip the internal EWI patch FX (used when [`crate::Rig`] runs `FxMode::Dry` or `Custom`).
    pub bypass_fx: bool,
    voice: Voice,
    octave: Voice,
    breath: BreathSmoother,
    gate_env: f32,
    pitch: f32,
    bend_slow: f32,
    age: f32,
    fx: Fx,
    limiter: Limiter,
    scratch: [f32; CONTROL_FRAMES],
    scratch_r: [f32; CONTROL_FRAMES],
    octave_scratch: [f32; CONTROL_FRAMES],
    octave_scratch_r: [f32; CONTROL_FRAMES],
}

impl Engine {
    pub fn new(sample_rate: f32) -> Self {
        Self {
            params: PreviewParams { sample_rate, ..PreviewParams::default() },
            perf: Performance::default(),
            bypass_fx: false,
            voice: Voice::default(),
            octave: Voice::default(),
            breath: BreathSmoother::default(),
            gate_env: 0.0,
            pitch: 60.0,
            bend_slow: 0.0,
            age: 0.0,
            fx: Fx::new(sample_rate),
            limiter: Limiter::new(sample_rate, KNEE, LIMIT),
            scratch: [0.0; CONTROL_FRAMES],
            scratch_r: [0.0; CONTROL_FRAMES],
            octave_scratch: [f32::default(); CONTROL_FRAMES],
            octave_scratch_r: [f32::default(); CONTROL_FRAMES],
        }
    }

    /// Silence everything, including FX tails.
    pub fn reset(&mut self) {
        self.perf.reset();
        self.clear();
    }

    /// Silences the sound itself, leaving the part it plays alone.
    pub fn clear(&mut self) {
        self.voice.reset();
        self.octave.reset();
        self.breath.reset();
        self.gate_env = 0.0;
        self.bend_slow = 0.0;
        self.age = 0.0;
        self.fx.reset();
        self.limiter.reset();
    }

    pub fn midi(&mut self, status: u8, d1: u8, d2: u8) {
        self.perf.midi(status, d1, d2);
    }

    /// Direct control for tests and offline rendering.
    pub fn set_note(&mut self, note: f32, gate: bool) {
        let note = note.round().clamp(0.0, 127.0) as u8;
        if gate {
            self.perf.part.all_keys_up();
            self.perf.part.apply(Value::KeyDown { key: note.into(), pitch: note.into(), velocity: None });
        } else {
            self.perf.part.all_keys_up();
        }
    }

    pub fn set_breath(&mut self, breath: f32) {
        self.perf.part.apply(Value::Breath(breath / 127.0));
    }

    pub fn render(&mut self, patch: &EwiPatch, out: &mut [f32]) {
        let sr = self.params.sample_rate.max(1.0);
        for chunk in out.chunks_mut(CONTROL_FRAMES) {
            let ctl = self.perf.part.tick(chunk.len() as f32 / sr);
            self.render_mono_block(&ctl, patch, chunk);
        }
    }

    /// Stereo render with optional [`SynthExt`] extensions, stereo chorus/delay/reverb, and
    /// stereo-linked peak limiting.
    pub fn render_stereo(&mut self, patch: &EwiPatch, ext: &SynthExt, left: &mut [f32], right: &mut [f32]) {
        let sr = self.params.sample_rate.max(1.0);
        for (l_chunk, r_chunk) in left.chunks_mut(CONTROL_FRAMES).zip(right.chunks_mut(CONTROL_FRAMES)) {
            let ctl = self.perf.part.tick(l_chunk.len() as f32 / sr);
            self.render_block(&ctl, patch, ext, l_chunk, r_chunk);
        }
    }

    /// One control block (at most 16 frames) of a part whose tick the caller has already run.
    pub fn render_block(
        &mut self,
        ctl: &Control,
        patch: &EwiPatch,
        ext: &SynthExt,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        let sr = self.params.sample_rate.max(1.0);
        let n = left.len().min(right.len());
        let block_s = n as f32 / sr;

        let triggers = ctl.triggers;
        let bend = Self::bend_semitones(ctl, patch);
        self.bend_slow += (bend - self.bend_slow) * (1.0 - (-std::f32::consts::TAU * VIBRATO_SPLIT_HZ * block_s).exp());
        let vibrato = bend - self.bend_slow;
        let target_note = ctl.pitch;
        if triggers.rising {
            self.age = 0.0;
            self.pitch = target_note;
        } else if triggers.legato && patch.key_trigger == 1 {
            self.age = 0.0;
        }
        self.pitch = self.glide_with_legato(ctl, target_note, block_s, ext.legato_glide_ms);
        let pitch = self.pitch + bend;

        let breath = self.breath.advance(ctl.breath, n, sr);
        let gate_target = if ctl.gate { 1.0 } else { 0.0 };
        let g0 = self.gate_env;
        let tau = if ctl.gate { GATE_ATTACK_S } else { GATE_RELEASE_S };
        let mut g1 = g0 + (gate_target - g0) * (1.0 - (-block_s / tau).exp());
        if !ctl.gate && g1 < SILENT {
            g1 = 0.0;
        }
        self.gate_env = g1;

        let (dl, dr) = (&mut self.scratch[..n], &mut self.scratch_r[..n]);
        if g0 <= 0.0 && g1 <= 0.0 {
            dl.fill(0.0);
            dr.fill(0.0);
        } else {
            let input = VoiceInput { pitch, breath, age: self.age };
            self.voice.render_stereo(patch, ext, sr, input, vibrato, dl, dr);
            if self.params.octave {
                let (ol, or_) = (&mut self.octave_scratch[..n], &mut self.octave_scratch_r[..n]);
                let level = patch.octave_level as f32 / 127.0;
                self.octave.render_stereo(
                    patch,
                    ext,
                    sr,
                    VoiceInput { pitch: pitch - 12.0, ..input },
                    vibrato,
                    ol,
                    or_,
                );
                for i in 0..n {
                    dl[i] = (dl[i] + ol[i] * level) * 0.75;
                    dr[i] = (dr[i] + or_[i] * level) * 0.75;
                }
            }
            let trem = if patch.bite_tremolo > 0 {
                (1.0 + (patch.bite_tremolo as f32 / 127.0) * vibrato * 0.6).clamp(0.4, 1.4)
            } else {
                1.0
            };
            let step = (g1 - g0) / n as f32;
            for i in 0..n {
                let env = (g0 + step * (i + 1) as f32) * trem;
                dl[i] *= env;
                dr[i] *= env;
            }
        }
        self.age = (self.age + block_s).min(60.0);

        for i in 0..n {
            let (l, r) = if self.bypass_fx {
                (self.scratch[i], self.scratch_r[i])
            } else {
                self.fx.tick_stereo(self.scratch[i], self.scratch_r[i], patch, ext.ping_pong)
            };
            let l = if l.is_finite() { l } else { 0.0 };
            let r = if r.is_finite() { r } else { 0.0 };
            let gain = self.limiter.gain(l.abs().max(r.abs()));
            left[i] = l * gain;
            right[i] = r * gain;
        }
    }

    fn render_mono_block(&mut self, ctl: &Control, patch: &EwiPatch, out: &mut [f32]) {
        let sr = self.params.sample_rate.max(1.0);
        let n = out.len();
        let block_s = n as f32 / sr;

        let triggers = ctl.triggers;
        let bend = Self::bend_semitones(ctl, patch);
        let target_note = ctl.pitch;
        if triggers.rising {
            self.age = 0.0;
            self.pitch = target_note;
        } else if triggers.legato && patch.key_trigger == 1 {
            self.age = 0.0;
        }
        self.pitch = self.glide(ctl, target_note, block_s);
        let pitch = self.pitch + bend;

        let breath = self.breath.advance(ctl.breath, n, sr);
        let gate_target = if ctl.gate { 1.0 } else { 0.0 };
        let g0 = self.gate_env;
        let tau = if ctl.gate { GATE_ATTACK_S } else { GATE_RELEASE_S };
        let mut g1 = g0 + (gate_target - g0) * (1.0 - (-block_s / tau).exp());
        if !ctl.gate && g1 < SILENT {
            g1 = 0.0;
        }
        self.gate_env = g1;

        let dry = &mut self.scratch[..n];
        if g0 <= 0.0 && g1 <= 0.0 {
            dry.fill(0.0);
        } else {
            let input = VoiceInput { pitch, breath, age: self.age };
            self.voice.render(patch, sr, input, dry);
            if self.params.octave {
                let oct = &mut self.octave_scratch[..n];
                let level = patch.octave_level as f32 / 127.0;
                self.octave.render(patch, sr, VoiceInput { pitch: pitch - 12.0, ..input }, oct);
                for (d, o) in dry.iter_mut().zip(oct.iter()) {
                    *d = (*d + *o * level) * 0.75;
                }
            }
            let step = (g1 - g0) / n as f32;
            for (i, d) in dry.iter_mut().enumerate() {
                *d *= g0 + step * (i + 1) as f32;
            }
        }
        self.age = (self.age + block_s).min(60.0);

        for (o, d) in out.iter_mut().zip(self.scratch[..n].iter()) {
            let y = if self.bypass_fx { *d } else { self.fx.tick(*d, patch) };
            *o = y.clamp(-1.0, 1.0);
        }
    }

    /// Bend range 0 is treated as 2 semitones so bite vibrato stays audible.
    fn bend_semitones(ctl: &Control, patch: &EwiPatch) -> f32 {
        let range = if patch.bend_range == 0 { 2.0 } else { patch.bend_range as f32 };
        let st = ctl.bend_semitones(range);
        if patch.bend_step_mode > 0 {
            // The player's own bend goes in steps, not what a pedal adds.
            (st - ctl.bend_add).round() + ctl.bend_add
        } else {
            st
        }
    }

    fn glide(&self, ctl: &Control, target: f32, block_s: f32) -> f32 {
        let tau = ctl.glide_s;
        if tau <= 0.0 {
            return target;
        }
        self.pitch + (target - self.pitch) * (1.0 - (-block_s / tau).exp())
    }

    fn glide_with_legato(&self, ctl: &Control, target: f32, block_s: f32, legato_ms: f32) -> f32 {
        let plate_tau = ctl.glide_s;
        let legato_tau = if ctl.gate && legato_ms > 0.0 { (legato_ms / 1000.0 / 9f32.ln()).max(1e-4) } else { 0.0 };
        let tau = plate_tau.max(legato_tau);
        if tau <= 0.0 {
            return target;
        }
        self.pitch + (target - self.pitch) * (1.0 - (-block_s / tau).exp())
    }
}

/// Offline helper for tests.
pub fn render_patch(patch: &EwiPatch, sample_rate: f32, note: f32, breath: f32, frames: usize) -> Vec<f32> {
    let mut engine = Engine::new(sample_rate);
    engine.set_note(note, true);
    engine.set_breath(breath);
    let mut out = vec![0.0; frames];
    engine.render(patch, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::test_patch;
    use crate::EwiPatch;

    const SR: f32 = 48_000.0;

    fn peak(buf: &[f32]) -> f32 {
        buf.iter().fold(0.0f32, |p, s| p.max(s.abs()))
    }

    fn dry_patch() -> EwiPatch {
        dry(test_patch())
    }

    fn dry(mut patch: EwiPatch) -> EwiPatch {
        patch.reverb_level = 0;
        patch.delay_level = 0;
        patch.chorus_switch = 0;
        patch
    }

    #[test]
    fn render_is_deterministic_enough() {
        let patch = test_patch();
        let a = render_patch(&patch, SR, 60.0, 90.0, 4096);
        let b = render_patch(&patch, SR, 60.0, 90.0, 4096);
        assert!(a.iter().all(|s| s.is_finite()));
        assert_eq!(a, b);
        assert!(peak(&a) > 0.01);
        assert!(peak(&a) <= 1.0);
    }

    #[test]
    fn gated_off_is_silent_without_breath() {
        let patch = test_patch();
        let mut engine = Engine::new(SR);
        let mut out = [0.0; 256];
        engine.render(&patch, &mut out);
        assert!(peak(&out) < 1e-6);
    }

    #[test]
    fn gated_off_is_silent_even_with_breath() {
        let patch = dry_patch();
        let mut engine = Engine::new(SR);
        engine.set_breath(90.0);
        let mut out = [0.0; 256];
        engine.render(&patch, &mut out);
        assert!(peak(&out) < 1e-6);
    }

    #[test]
    fn onset_is_audible_within_3ms() {
        let Some(saw) = crate::test_support::singing_saw() else {
            return;
        };
        let patch = dry(saw);
        let mut engine = Engine::new(SR);
        engine.midi(0xb0, 2, 100);
        engine.midi(0x90, 60, 100);
        let mut out = vec![0.0; (SR * 0.003) as usize];
        engine.render(&patch, &mut out);
        let mut steady = vec![0.0; 4800];
        engine.render(&patch, &mut steady);
        let tail = &out[out.len() - 16..];
        assert!(peak(tail) > 0.4 * peak(&steady), "onset {} vs steady {}", peak(tail), peak(&steady));
    }

    #[test]
    fn note_off_releases_without_a_click_then_goes_silent() {
        let patch = dry_patch();
        let mut engine = Engine::new(SR);
        engine.midi(0xb0, 2, 100);
        engine.midi(0x90, 60, 100);
        let mut out = vec![0.0; 4800];
        engine.render(&patch, &mut out);
        let before = peak(&out);
        engine.midi(0x80, 60, 0);
        let mut first = [0.0; 16];
        engine.render(&patch, &mut first);
        assert!(peak(&first) > 0.1 * before, "release cut hard");
        let mut rest = vec![0.0; 4800];
        engine.render(&patch, &mut rest);
        assert!(peak(&rest[rest.len() - 256..]) < 1e-6);
    }

    #[test]
    fn fast_legato_never_drops_out() {
        let patch = dry_patch();
        let mut engine = Engine::new(SR);
        engine.midi(0xb0, 2, 100);
        engine.midi(0x90, 60, 100);
        let mut out = [0.0; 128];
        engine.render(&patch, &mut out);
        for step in 0..40u8 {
            let next = 60 + (step % 7) + 1;
            let prev = if step == 0 { 60 } else { 60 + ((step - 1) % 7) + 1 };
            engine.midi(0x90, next, 100);
            engine.midi(0x80, prev, 0);
            engine.render(&patch, &mut out);
            assert!(engine.perf.part.gate);
            assert!(peak(&out) > 0.02, "dropout at step {step}");
        }
    }

    #[test]
    fn fx_tail_continues_after_note_off() {
        let patch = test_patch();
        assert!(patch.reverb_level > 0);
        let mut engine = Engine::new(SR);
        engine.midi(0xb0, 2, 100);
        engine.midi(0x90, 60, 100);
        let mut out = vec![0.0; 9600];
        engine.render(&patch, &mut out);
        engine.midi(0x80, 60, 0);
        engine.render(&patch, &mut out[..2400]);
        engine.render(&patch, &mut out[..2400]);
        assert!(peak(&out[..2400]) > 1e-4, "reverb tail was cut");
    }

    #[test]
    fn pitch_bend_raises_pitch() {
        let mut patch = dry_patch();
        patch.bend_range = 3;
        let mut engine = Engine::new(SR);
        engine.midi(0xe0, 0x7f, 0x7f);
        assert!((Engine::bend_semitones(&engine.perf.part.tick(16.0 / SR), &patch) - 3.0).abs() < 0.01);
    }

    #[test]
    fn glide_approaches_target_gradually() {
        let patch = dry_patch();
        let mut engine = Engine::new(SR);
        engine.midi(0xb0, 65, 127);
        engine.midi(0xb0, 5, 64);
        engine.midi(0x90, 60, 100);
        let mut out = [0.0; 16];
        engine.render(&patch, &mut out);
        engine.midi(0x90, 72, 100);
        engine.render(&patch, &mut out);
        assert!(engine.pitch > 60.0 && engine.pitch < 72.0);
    }

    #[test]
    fn glide_works_with_cc5_alone_without_cc65() {
        let patch = dry_patch();
        let mut engine = Engine::new(SR);
        engine.midi(0xb0, 5, 64);
        engine.midi(0x90, 60, 100);
        let mut out = [0.0; 16];
        engine.render(&patch, &mut out);
        engine.midi(0x90, 72, 100);
        engine.render(&patch, &mut out);
        assert!(engine.pitch > 60.0 && engine.pitch < 72.0);
    }
}
