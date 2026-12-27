//! Shared articulation: raw EWI performance -> musical events every model understands.
//!
//! The EWI has no tongue sensor. A note-on from silence is an attack whose kind is read
//! from the breath around it; a key change with breath held is a slur. Runs per control
//! block on the audio thread; never allocates.
//!
//! What the breath shows (measured on 121 attacks in EWI4000s takes): a tongued
//! attack is a *step*. The pressure built up behind the tongue reaches the sensor at once:
//! the first breath message after silence is already at 50–115, the plateau follows within
//! one message (CC 2 on a 5.85 ms tick), and note-on comes ~9 ms later. 93 % of attacks rose in
//! ≤ 12 ms; the few slow ones (≥ 40 ms) are breath attacks, with note-on at low breath. So
//! strength measures how *suddenly* the breath reached its level (rise time to 80 % of it),
//! not how much it rose: 1 = a normal tongued step, 0 = a breath attack, and dynamics stay
//! separate. A harder accent shows as breath overshoot after the step, which every model
//! follows through breath anyway.

use crate::synth::Triggers;

const HISTORY_STEP_S: f32 = 0.001;
/// Breath history (1 ms steps): long enough to see a slow breath attack.
const HISTORY: usize = 128;
/// Breath at or below this (0–127, after the idle floor) counts as silence before an attack.
const QUIET: f32 = 15.0;
/// Rise time (silence → 80 % of the level reached) of a tongued step and of a breath attack.
const STEP_MS: f32 = 15.0;
const BREATH_ATTACK_MS: f32 = 50.0;
/// A note-on long after the breath settled was started by the fingers, not the breath.
const FINGER_ATTACK_MS: f32 = 30.0;
/// Below this level the rise is still in progress: a tongued step is above it by note-on.
const STEP_LEVEL: f32 = 35.0;
/// Tonguing strength is refined while the attack's breath is still developing.
const STRENGTH_WINDOW_S: f32 = 0.06;
/// Breath still rising by more than this share of its level (or `SETTLE_MIN` units, above the
/// EWI's 7-bit jitter on a held note) over `SETTLE_STEPS` means the rise is not over: the
/// attack is at least as slow as the time since the silence.
const SETTLE_SHARE: f32 = 0.03;
const SETTLE_MIN: f32 = 1.5;
const SETTLE_STEPS: usize = 10;
const ATTACK_WINDOW_S: f32 = 0.08;
const SLUR_WINDOW_S: f32 = 0.06;
const RELEASE_WINDOW_S: f32 = 0.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Silent,
    Attack,
    Sustain,
    Slur,
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Articulation {
    pub phase: Phase,
    /// Seconds since the current phase began.
    pub since: f32,
    /// Seconds since the last tongued attack.
    pub since_attack: f32,
    /// Tonguing of the current phrase, 0 (breath attack) ..= 1 (a tongued step: the normal
    /// EWI attack). Accents beyond that are in the breath itself (overshoot).
    pub strength: f32,
    /// Semitones of the last slur, signed.
    pub interval: i16,
    /// The last slur jumped an octave or more, or crossed the register break.
    pub register_change: bool,
    /// The keys of the last slur, so each sound can apply its own register break.
    pub from: u8,
    pub to: u8,
}

impl Articulation {
    /// As heard by a sound whose upper register starts at `register_break` (0 = none).
    pub fn for_break(mut self, register_break: u8) -> Self {
        self.register_change |= crosses(self.from, self.to, register_break);
        self
    }
}

impl Default for Articulation {
    fn default() -> Self {
        Self {
            phase: Phase::Silent,
            since: 0.0,
            since_attack: RELEASE_WINDOW_S,
            strength: 0.0,
            interval: 0,
            register_change: false,
            from: 0,
            to: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Articulator {
    state: Articulation,
    note: u8,
    history: [f32; HISTORY],
    head: usize,
    clock: f32,
    /// First note of the upper register (e.g. clarinet clarion); 0 disables.
    pub register_break: u8,
}

impl Articulator {
    pub fn new(register_break: u8) -> Self {
        Self { state: Articulation::default(), note: 60, history: [0.0; HISTORY], head: 0, clock: 0.0, register_break }
    }

    pub fn reset(&mut self) {
        *self = Self::new(self.register_break);
    }

    pub fn state(&self) -> Articulation {
        self.state
    }

    /// Advance one control block. `breath` is the unsmoothed 0..=127 value.
    pub fn update(&mut self, triggers: Triggers, gate: bool, note: u8, breath: f32, block_s: f32) -> Articulation {
        self.sample(breath, block_s);
        let s = &mut self.state;
        s.since += block_s;
        s.since_attack = (s.since_attack + block_s).min(60.0);

        if triggers.rising {
            *s = Articulation {
                phase: Phase::Attack,
                since: 0.0,
                since_attack: 0.0,
                strength: 0.0,
                interval: 0,
                register_change: false,
                from: 0,
                to: 0,
            };
        } else if triggers.legato && gate {
            let interval = note as i16 - self.note as i16;
            s.phase = Phase::Slur;
            s.since = 0.0;
            s.interval = interval;
            (s.from, s.to) = (self.note, note);
            s.register_change = interval.abs() >= 12 || crosses(self.note, note, self.register_break);
        }
        if gate && s.since_attack < STRENGTH_WINDOW_S {
            let since_ms = s.since_attack * 1000.0;
            let strength = self.attack_strength(since_ms);
            self.state.strength = strength;
        }
        let s = &mut self.state;

        let next = match s.phase {
            Phase::Attack | Phase::Sustain | Phase::Slur if !gate => Some(Phase::Release),
            Phase::Attack if s.since >= ATTACK_WINDOW_S => Some(Phase::Sustain),
            Phase::Slur if s.since >= SLUR_WINDOW_S => Some(Phase::Sustain),
            Phase::Release if s.since >= RELEASE_WINDOW_S => Some(Phase::Silent),
            _ => None,
        };
        if let Some(phase) = next {
            s.phase = phase;
            s.since = 0.0;
        }
        if gate {
            self.note = note;
        }
        self.state
    }

    fn sample(&mut self, breath: f32, block_s: f32) {
        self.clock += block_s;
        while self.clock >= HISTORY_STEP_S {
            self.clock -= HISTORY_STEP_S;
            self.head = (self.head + 1) % HISTORY;
            self.history[self.head] = breath;
        }
    }

    /// Breath `ago` history steps back (0 = the latest).
    fn past(&self, ago: usize) -> f32 {
        self.history[(self.head + HISTORY - ago % HISTORY) % HISTORY]
    }

    /// Strength of the attack whose note-on was `since_ms` ago, from the breath history.
    fn attack_strength(&self, since_ms: f32) -> f32 {
        // Silence before the attack: the latest quiet sample.
        let Some(quiet) = (0..HISTORY).find(|&k| self.past(k) <= QUIET) else {
            // Breath never left a high level within the history: the fingers started the note.
            return 0.0;
        };
        let peak = (0..quiet).map(|k| self.past(k)).fold(0.0f32, f32::max);
        if peak <= QUIET {
            // Note-on at threshold, breath still at the bottom of its rise.
            return 0.0;
        }
        // First sample after the silence at 80 % of the level reached so far.
        let reached = (0..quiet).rev().find(|&k| self.past(k) >= 0.8 * peak).unwrap_or(0);
        // On an unfinished ramp from silence, 80 % of the growing peak was crossed recently
        // (`reached < quiet / 2`); once the step has spent most of the time above 80 %, a gentle
        // swell on the held note is phrasing, not a slow breath attack.
        let rising = reached * 2 < quiet
            && self.past(0) - self.past(SETTLE_STEPS.min(quiet)) > (SETTLE_SHARE * peak).max(SETTLE_MIN);
        let steps = if rising { quiet } else { quiet - reached };
        let rise_ms = steps as f32 * HISTORY_STEP_S * 1000.0;
        let settled_ms = reached as f32 * HISTORY_STEP_S * 1000.0 - since_ms;
        if settled_ms > FINGER_ATTACK_MS {
            return 0.0;
        }
        let sudden = smoothstep((BREATH_ATTACK_MS - rise_ms) / (BREATH_ATTACK_MS - STEP_MS));
        // While the level is still low the rise may be in progress (a breath attack's note-on
        // comes at threshold); a tongued step is well above it by note-on.
        sudden * smoothstep((peak - QUIET) / (STEP_LEVEL - QUIET))
    }
}

fn crosses(from: u8, to: u8, register_break: u8) -> bool {
    register_break > 0 && (from < register_break) != (to < register_break)
}

pub(crate) fn smoothstep(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK_S: f32 = 16.0 / 48_000.0;

    fn run(a: &mut Articulator, blocks: usize, gate: bool, note: u8, breath: impl Fn(usize) -> f32) -> Articulation {
        let mut s = a.state();
        for i in 0..blocks {
            s = a.update(Triggers::default(), gate, note, breath(i), BLOCK_S);
        }
        s
    }

    fn attack_after_ramp(ramp_ms: f32) -> f32 {
        let mut a = Articulator::new(0);
        let blocks = (ramp_ms / 1000.0 / BLOCK_S) as usize;
        // The EWI sends note-on when breath crosses its threshold, early in the ramp.
        let on_at = blocks / 5;
        let ramp = |i: usize| 100.0 * (i as f32 / blocks as f32).min(1.0);
        run(&mut a, on_at, false, 60, ramp);
        let rising = Triggers { rising: true, legato: false };
        a.update(rising, true, 60, ramp(on_at), BLOCK_S);
        run(&mut a, blocks, true, 60, |i| ramp(i + on_at + 1)).strength
    }

    #[test]
    fn hard_tongue_is_strong_and_breath_attack_is_soft() {
        let hard = attack_after_ramp(8.0);
        let soft = attack_after_ramp(250.0);
        assert!(hard > 0.8, "hard tongue {hard}");
        assert!(soft < 0.1, "breath attack {soft}");
    }

    /// Breath messages `(ms, value)` every few ms as the EWI sends them, note-on at `on_ms`;
    /// returns the strength once the decision window has closed.
    fn take(messages: &[(f32, f32)], on_ms: f32) -> f32 {
        let mut a = Articulator::new(0);
        let mut breath = 0.0;
        let mut t = 0.0;
        let mut on = false;
        let mut s = a.state();
        while t < on_ms + 70.0 {
            if let Some(&(_, v)) = messages.iter().rev().find(|(m, _)| *m <= t) {
                breath = v;
            }
            let rising = !on && t >= on_ms;
            on |= rising;
            s = a.update(Triggers { rising, legato: false }, on, 60, breath, BLOCK_S);
            t += BLOCK_S * 1000.0;
        }
        s.strength
    }

    #[test]
    fn ewi_takes_read_as_tongue_breath_or_fingers() {
        // Measured on EWI4000s takes: a tongued attack is a step (first message at ~3/4 of the
        // level, the next at it, CC on a ~6 ms tick), note-on ~9 ms after the first message.
        let step: Vec<(f32, f32)> = vec![(0.0, 0.0), (100.0, 75.0), (107.0, 100.0), (114.0, 101.0), (121.0, 100.0)];
        assert!(take(&step, 109.0) > 0.9, "tongued step");
        // A soft tongued step (mf) is still a tongue: strength is how sudden, not how loud.
        let soft: Vec<(f32, f32)> = vec![(0.0, 0.0), (100.0, 45.0), (107.0, 60.0), (114.0, 61.0)];
        assert!(take(&soft, 109.0) > 0.9, "soft tongued step");
        // A tongued step that swells into the note afterwards stays tongued through the window.
        let swell: Vec<(f32, f32)> =
            vec![(0.0, 0.0), (100.0, 58.0), (107.0, 60.0), (130.0, 62.0), (140.0, 66.0), (150.0, 71.0), (160.0, 75.0)];
        assert!(take(&swell, 109.0) > 0.9, "tongued step with post-attack swell");
        // A breath attack: rising over 150 ms, note-on at the threshold.
        let breath: Vec<(f32, f32)> = (0..30).map(|k| (100.0 + 7.0 * k as f32, (k as f32 * 4.0).min(100.0))).collect();
        assert!(take(&breath, 114.0) < 0.2, "breath attack");
        // Fingers: breath already settled for 200 ms when the key closes.
        let fingers: Vec<(f32, f32)> = vec![(0.0, 0.0), (100.0, 80.0), (107.0, 90.0)];
        assert!(take(&fingers, 300.0) < 0.1, "finger attack");
    }

    #[test]
    fn phases_follow_attack_slur_release() {
        let mut a = Articulator::new(0);
        let s = a.update(Triggers { rising: true, legato: false }, true, 60, 80.0, BLOCK_S);
        assert_eq!(s.phase, Phase::Attack);
        let s = run(&mut a, 300, true, 60, |_| 80.0);
        assert_eq!(s.phase, Phase::Sustain);
        let s = a.update(Triggers { rising: false, legato: true }, true, 62, 80.0, BLOCK_S);
        assert_eq!((s.phase, s.interval, s.register_change), (Phase::Slur, 2, false));
        let s = run(&mut a, 1, false, 62, |_| 0.0);
        assert_eq!(s.phase, Phase::Release);
        let s = run(&mut a, 2000, false, 62, |_| 0.0);
        assert_eq!(s.phase, Phase::Silent);
    }

    #[test]
    fn octave_and_register_break_are_register_changes() {
        let mut a = Articulator::new(69);
        a.update(Triggers { rising: true, legato: false }, true, 60, 80.0, BLOCK_S);
        let legato = Triggers { rising: false, legato: true };
        assert!(a.update(legato, true, 72, 80.0, BLOCK_S).register_change);
        assert!(!a.update(legato, true, 74, 80.0, BLOCK_S).register_change);
        assert!(a.update(legato, true, 67, 80.0, BLOCK_S).register_change);
    }
}
