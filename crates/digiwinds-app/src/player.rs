//! A simulated player. Told which notes to play, it does what a player does with breath, tongue
//! and fingers: a tongued note starts with a step of breath, a slurred one keeps the breath, long
//! notes live and get a late vibrato, high notes get more breath, and no two notes are quite the
//! same. It plays the keys of a client and the pieces of [`crate::demo`].
//!
//! It runs on the audio thread: nothing here allocates.

use digiwinds_core::analysis::card;
use digiwinds_core::perform::Value;

use crate::library::Sound;

/// The keys it presses, which no MIDI message can produce.
const KEYS: [u16; 2] = [u16::MAX - 1, u16::MAX - 2];
/// Seconds between two steps, near the 5.9 ms at which a wind controller sends its breath.
pub const STEP_S: f32 = 0.005;
/// Breath that is as good as none.
const QUIET: f32 = 0.03;
/// Changes smaller than these are not worth a value.
const BREATH_STEP: f32 = 0.0015;
const PITCH_STEP: f32 = 0.002;

/// How the players of an instrument play it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Manner {
    /// Time constant of the breath at the start of a note.
    pub attack_s: f32,
    /// Vibrato: how fast, how much of it in the pitch and how much in the breath (a share).
    pub vibrato_hz: f32,
    pub vibrato_cents: f32,
    pub vibrato_breath: f32,
    /// How far below the note a loose player begins, in semitones.
    pub scoop: f32,
    /// Share of breath added per octave above the middle of the range.
    pub push: f32,
    /// The notes it plays with ease.
    pub low: u8,
    pub high: u8,
}

const SYNTH: Manner = Manner {
    attack_s: 0.005,
    vibrato_hz: 5.2,
    vibrato_cents: 16.0,
    vibrato_breath: 0.03,
    scoop: 0.5,
    push: 0.03,
    low: 36,
    high: 96,
};
const FLUTE: Manner =
    Manner { attack_s: 0.009, vibrato_cents: 9.0, vibrato_breath: 0.06, scoop: 0.15, push: 0.08, ..SYNTH };
const REED: Manner =
    Manner { attack_s: 0.006, vibrato_hz: 5.5, vibrato_cents: 11.0, vibrato_breath: 0.03, scoop: 0.15, ..SYNTH };
const CLARINET: Manner = Manner { vibrato_cents: 2.0, vibrato_breath: 0.01, scoop: 0.3, ..SYNTH };
const SAX: Manner = Manner { vibrato_hz: 5.3, vibrato_cents: 20.0, vibrato_breath: 0.04, scoop: 0.6, ..SYNTH };
const TRUMPET: Manner =
    Manner { vibrato_hz: 5.6, vibrato_cents: 13.0, vibrato_breath: 0.03, scoop: 0.4, push: 0.06, ..SYNTH };
const HORN: Manner =
    Manner { attack_s: 0.012, vibrato_cents: 3.0, vibrato_breath: 0.015, scoop: 0.2, push: 0.06, ..SYNTH };
const BOWED: Manner =
    Manner { attack_s: 0.02, vibrato_hz: 5.8, vibrato_cents: 24.0, vibrato_breath: 0.02, scoop: 0.3, ..SYNTH };
const VOICE: Manner =
    Manner { attack_s: 0.02, vibrato_hz: 5.4, vibrato_cents: 38.0, vibrato_breath: 0.03, scoop: 0.5, ..SYNTH };

/// What has keys, bars or strings to pluck: no scoop, hardly any vibrato.
const STRUCK: Manner = Manner { vibrato_cents: 0.0, vibrato_breath: 0.02, scoop: 0.0, ..SYNTH };

/// Families, by what their names contain, with the notes they play with ease.
const FAMILIES: &[(&str, Manner, u8, u8)] = &[
    ("shakuhachi", FLUTE, 62, 88),
    ("panpipe", FLUTE, 57, 88),
    ("whistle", FLUTE, 62, 88),
    ("flugel", TRUMPET, 44, 76),
    ("flute", FLUTE, 60, 94),
    ("oboe", REED, 58, 89),
    ("bassoon", REED, 34, 72),
    ("english-horn", REED, 52, 79),
    ("duduk", REED, 55, 77),
    ("bass-clarinet", CLARINET, 36, 74),
    ("clarinet", CLARINET, 50, 87),
    ("soprano-sax", SAX, 56, 87),
    ("alto-sax", SAX, 49, 80),
    ("alto-cry", SAX, 49, 81),
    ("tenor-sax", SAX, 44, 75),
    ("midnight-sax", SAX, 44, 75),
    ("bari-growl", SAX, 34, 68),
    ("muted", TRUMPET, 54, 82),
    ("trumpet", TRUMPET, 54, 83),
    ("french-horn", HORN, 41, 77),
    ("nordic-horn", HORN, 48, 80),
    ("alp-horn", HORN, 41, 74),
    ("cello", BOWED, 36, 76),
    ("viola", BOWED, 48, 78),
    ("violin", BOWED, 55, 93),
    ("erhu", BOWED, 62, 90),
    ("vox-castrato", VOICE, 55, 81),
    ("armonica", SYNTH, 60, 96),
    ("round-bass", SYNTH, 28, 57),
    ("rubber-bass", SYNTH, 28, 57),
    ("overtone-singer", VOICE, 38, 62),
    ("horn-section", TRUMPET, 48, 77),
    ("amber-bow", BOWED, 50, 88),
    ("moon-whistle", VOICE, 67, 96),
    ("clay-ocarina", FLUTE, 65, 89),
    ("tape-flute", FLUTE, 55, 86),
    ("blues-harp", REED, 60, 89),
    ("rosewood", STRUCK, 48, 84),
    ("silver-pluck", STRUCK, 52, 88),
    ("rotor-organ", STRUCK, 48, 84),
    ("musette", STRUCK, 57, 88),
    ("pixel-hero", STRUCK, 57, 91),
];

impl Default for Manner {
    fn default() -> Self {
        SYNTH
    }
}

impl Manner {
    pub fn of(sound: &Sound) -> Self {
        let named = |name: &str| FAMILIES.iter().find(|f| name.contains(f.0));
        if let Some(&(_, manner, low, high)) = named(sound.family()).or_else(|| named(&sound.id)) {
            return Manner { low, high, ..manner };
        }
        if matches!(sound.engine(), digiwinds_core::EngineKind::Ewi | digiwinds_core::EngineKind::Synth) {
            return SYNTH;
        }
        let (low, high) = card::range(&sound.model, sound.ref_note);
        Manner { low, high, ..SYNTH }
    }

    fn middle(&self) -> f32 {
        (f32::from(self.low) + f32::from(self.high)) / 2.0
    }

    /// The octaves, in semitones, by which notes from this list are best moved.
    pub fn octaves(&self, notes: impl Iterator<Item = u8> + Clone) -> i32 {
        let cost = |shift: i32| {
            let (mut outside, mut sum, mut count) = (0.0f32, 0.0f32, 0.0f32);
            for note in notes.clone() {
                let note = i32::from(note) + shift;
                outside += f32::from(!(i32::from(self.low)..=i32::from(self.high)).contains(&note));
                sum += note as f32;
                count += 1.0;
            }
            let count = count.max(1.0);
            outside / count * 100.0 + (sum / count - self.middle()).abs() + (shift.abs() / 3) as f32
        };
        [0, -12, 12, -24, 24, -36, 36].into_iter().min_by(|a, b| cost(*a).total_cmp(&cost(*b))).unwrap_or(0)
    }

    /// `note` moved by octaves into the range.
    pub fn fold(&self, mut note: i32) -> u8 {
        while note > i32::from(self.high) {
            note -= 12;
        }
        while note < i32::from(self.low) {
            note += 12;
        }
        note.clamp(0, 127) as u8
    }
}

/// One note as it is asked for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Note {
    pub pitch: u8,
    /// 0 (as soft as can be) to 1.
    pub loud: f32,
    /// Changes the key and keeps the breath, if a note is sounding.
    pub slur: bool,
    /// 0 to 1: how much harder than usual the note begins.
    pub accent: f32,
    /// Semitones below the note at which it begins, beside what the manner does by itself.
    pub scoop: f32,
    /// Seconds it will last; 0 if that is not known.
    pub length: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    Rest,
    /// The tongue has closed; the breath starts at the next step.
    Tongue,
    /// The breath has started; the key follows at the next step, as on a wind controller.
    Blow,
    Sound,
    /// Dying away in this many seconds, falling by so many semitones.
    Taper(f32, f32),
}

/// A slow random movement between -1 and 1.
#[derive(Debug, Clone, Copy, Default)]
struct Wander {
    to: f32,
    at: f32,
    left: f32,
}

impl Wander {
    fn step(&mut self, dt: f32, seconds: f32, random: &mut Random) -> f32 {
        self.left -= dt;
        if self.left <= 0.0 {
            self.left = seconds * (0.6 + 0.8 * random.unit());
            self.to = 2.0 * random.unit() - 1.0;
        }
        self.at += (self.to - self.at) * (dt * 2.5 / seconds).min(1.0);
        self.at
    }
}

/// Repeatable: the same seed plays the same way.
#[derive(Debug, Clone, Copy)]
pub struct Random(u32);

impl Random {
    pub fn new(seed: u32) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9) | 1)
    }

    /// 0 to 1.
    pub fn unit(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / (1 << 24) as f32
    }
}

#[derive(Debug, Clone)]
pub struct Player {
    pub manner: Manner,
    /// 0: every note begins on its pitch. 1: a jazz player.
    pub looseness: f32,
    /// A struck instrument: its breath dies away with this time constant.
    pub strike: Option<f32>,
    state: State,
    asked: Option<Note>,
    note: Note,
    /// The key that is down.
    key: Option<u16>,
    /// Seconds since the note was tongued, and since its key went down.
    tongued: f32,
    age: f32,
    loud: f32,
    begin_below: f32,
    vibrato: f32,
    phase: f32,
    breath: f32,
    sent: (f32, f32),
    random: Random,
    living: Wander,
    drift: Wander,
    rate: Wander,
}

impl Player {
    pub fn new(manner: Manner, seed: u32) -> Self {
        Self {
            manner,
            looseness: 0.5,
            strike: None,
            state: State::Rest,
            asked: None,
            note: Note { pitch: 60, loud: 0.6, slur: false, accent: 0.0, scoop: 0.0, length: 0.0 },
            key: None,
            tongued: 0.0,
            age: 0.0,
            loud: 0.6,
            begin_below: 0.0,
            vibrato: 0.0,
            phase: 0.0,
            breath: 0.0,
            sent: (0.0, 0.0),
            random: Random::new(seed),
            living: Wander::default(),
            drift: Wander::default(),
            rate: Wander::default(),
        }
    }

    pub fn play(&mut self, note: Note) {
        self.asked = Some(note);
    }

    /// Louder or softer while the note sounds.
    pub fn shape(&mut self, loud: f32) {
        self.note.loud = loud;
        if let Some(asked) = &mut self.asked {
            asked.loud = loud;
        }
    }

    /// Ends the note within `seconds`, letting it fall by `semitones`.
    pub fn release(&mut self, seconds: f32, semitones: f32) {
        if self.asked.take().is_some() && self.key.is_none() || self.state != State::Rest {
            self.age = 0.0;
            self.state = State::Taper(seconds.max(STEP_S), semitones);
        }
    }

    /// The note that sounds, or is about to.
    pub fn sounding(&self) -> Option<Note> {
        self.asked.or((self.state != State::Rest).then_some(self.note))
    }

    pub fn breath(&self) -> f32 {
        self.breath
    }

    /// Lets go of everything at once.
    pub fn cut(&mut self, mut emit: impl FnMut(Value)) {
        self.asked = None;
        if self.state == State::Rest && self.key.is_none() {
            return;
        }
        self.state = State::Rest;
        self.key_up(&mut emit);
        self.send(0.0, 0.0, &mut emit);
    }

    /// The keys were let go behind its back, by a change of sound: it starts its note again.
    pub fn again(&mut self) {
        self.key = None;
        if matches!(self.state, State::Sound | State::Blow) {
            let asked = self.asked.unwrap_or(self.note);
            self.asked = Some(Note { slur: false, scoop: 0.0, ..asked });
        }
    }

    fn key_up(&mut self, emit: &mut impl FnMut(Value)) {
        if let Some(key) = self.key.take() {
            emit(Value::KeyUp { key });
        }
    }

    fn key_down(&mut self, emit: &mut impl FnMut(Value)) {
        let old = self.key;
        let key = if old == Some(KEYS[0]) { KEYS[1] } else { KEYS[0] };
        emit(Value::KeyDown { key, pitch: f32::from(self.note.pitch), velocity: None });
        // The old key comes up after the new one is down: a slur.
        self.key_up(emit);
        self.key = Some(key);
        self.age = 0.0;
        self.vibrato *= 0.3;
    }

    fn send(&mut self, breath: f32, pitch: f32, emit: &mut impl FnMut(Value)) {
        self.breath = breath;
        if (pitch - self.sent.1).abs() > PITCH_STEP || (pitch == 0.0 && self.sent.1 != 0.0) {
            self.sent.1 = pitch;
            emit(Value::BendAdd(pitch));
        }
        if (breath - self.sent.0).abs() > BREATH_STEP || (breath == 0.0 && self.sent.0 != 0.0) {
            self.sent.0 = breath;
            emit(Value::Breath(breath));
        }
    }

    /// Plays on for `dt` seconds.
    pub fn step(&mut self, dt: f32, mut emit: impl FnMut(Value)) {
        let emit = &mut emit;
        if let Some(note) = self.asked.take() {
            let slur = note.slur && self.state == State::Sound && self.key.is_some();
            self.note = note;
            if slur {
                self.key_down(emit);
            } else {
                self.key_up(emit);
                let begin = note.scoop + self.manner.scoop * self.looseness * (0.3 + 0.9 * self.random.unit());
                // Struck things and short notes have no time for it.
                self.begin_below = if self.strike.is_some() { 0.0 } else { begin };
                self.vibrato = 0.0;
                self.loud = note.loud;
                self.state = if self.breath > QUIET { State::Tongue } else { State::Blow };
                self.tongued = 0.0;
                self.age = 0.0;
                if self.state == State::Tongue {
                    return self.send(0.0, 0.0, emit);
                }
                let (breath, pitch) = self.blown(dt);
                return self.send(breath, pitch, emit);
            }
        }
        match self.state {
            State::Rest => return,
            State::Tongue => {
                self.state = State::Blow;
            }
            State::Blow => {
                self.state = State::Sound;
                self.key_down(emit);
            }
            State::Sound => {}
            State::Taper(seconds, semitones) => {
                self.age += dt;
                self.breath *= (-3.5 * dt / seconds).exp();
                let down = semitones * (self.age / seconds).min(1.0).powf(1.5);
                if self.breath < QUIET || self.age >= seconds * 1.2 {
                    self.state = State::Rest;
                    self.key_up(emit);
                    return self.send(0.0, 0.0, emit);
                }
                let breath = self.breath;
                return self.send(breath, -down, emit);
            }
        }
        let (breath, pitch) = self.blown(dt);
        self.send(breath, pitch, emit);
    }

    /// Breath and semitones beside the note, `dt` later.
    fn blown(&mut self, dt: f32) -> (f32, f32) {
        self.age += dt;
        self.tongued += dt;
        let (m, note) = (self.manner, self.note);
        self.loud += (note.loud - self.loud) * (dt / 0.03).min(1.0);
        let level = 0.3 + 0.62 * self.loud.clamp(0.0, 1.0);
        if let Some(decay) = self.strike {
            return ((level + 0.15 * note.accent).min(1.0) * (-self.tongued / decay).exp(), 0.0);
        }
        let higher = ((f32::from(note.pitch) - m.middle()) / 12.0).clamp(-1.5, 1.5);
        let rise = 1.0 - (-self.tongued / m.attack_s).exp();
        // The pressure behind the tongue goes over the level the note settles at.
        let over = 1.0 + (0.05 + 0.22 * note.accent) * (-self.tongued / 0.07).exp();
        let shape = match note.length {
            length if length > 0.7 => {
                let x = (self.age / length).min(1.0);
                1.0 + 0.06 * (x * std::f32::consts::PI).sin() - 0.07 * x
            }
            // It cannot know how long the key will be held, and saves its breath.
            0.0 => 1.0 - 0.14 * (1.0 - (-self.age / 4.0).exp()),
            _ => 1.0,
        };
        let long_enough = note.length == 0.0 || note.length > 0.45;
        if self.age > 0.26 && long_enough {
            self.vibrato += (1.0 - self.vibrato) * (dt / 0.35).min(1.0);
        }
        let hz = m.vibrato_hz * (1.0 + 0.07 * self.rate.step(dt, 0.7, &mut self.random));
        self.phase = (self.phase + hz * dt).fract();
        let wave = self.vibrato * (self.phase * std::f32::consts::TAU).sin();
        let living = 0.02 * self.living.step(dt, 0.25, &mut self.random);
        let drift = 0.03 * self.drift.step(dt, 0.5, &mut self.random);
        let breath = level * rise * over * shape * (1.0 + m.push * higher + m.vibrato_breath * wave + living);
        // The lip finds the note.
        let below = self.begin_below * (1.0 - self.tongued / (0.07 + 0.05 * self.begin_below)).max(0.0).powi(2);
        (breath.clamp(0.0, 1.0), wave * m.vibrato_cents / 100.0 + drift - below)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Library;

    fn note(pitch: u8, slur: bool) -> Note {
        Note { pitch, loud: 0.6, slur, accent: 0.0, scoop: 0.0, length: 0.0 }
    }

    /// What the player does in so many seconds, with the time of each value.
    fn run(player: &mut Player, seconds: f32) -> Vec<(f32, Value)> {
        let mut out = Vec::new();
        for i in 0..(seconds / STEP_S) as usize {
            player.step(STEP_S, |v| out.push((i as f32 * STEP_S, v)));
        }
        out
    }

    fn breaths(values: &[(f32, Value)]) -> Vec<(f32, f32)> {
        let of = |(t, v): &(f32, Value)| match v {
            Value::Breath(b) => Some((*t, *b)),
            _ => None,
        };
        values.iter().filter_map(of).collect()
    }

    fn keys(values: &[(f32, Value)]) -> String {
        let of = |(_, v): &(f32, Value)| match v {
            Value::KeyDown { pitch, .. } => Some(format!("+{pitch}")),
            Value::KeyUp { .. } => Some("-".into()),
            _ => None,
        };
        values.iter().filter_map(of).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn a_tongued_note_starts_with_a_step_of_breath_and_a_slur_keeps_it() {
        let mut player = Player::new(Manner::default(), 1);
        player.play(note(60, false));
        let first = run(&mut player, 0.3);
        // Most of the breath is there within 15 ms, and the key follows it.
        let breath = breaths(&first);
        assert!(breath.iter().any(|(t, b)| *t <= 0.015 && *b > 0.5), "{breath:?}");
        let down = first.iter().find(|(_, v)| matches!(v, Value::KeyDown { .. })).unwrap().0;
        assert!(down > 0.0 && down <= 0.01, "{down}");
        player.play(note(64, true));
        let slur = run(&mut player, 0.2);
        assert_eq!(keys(&slur), "+64 -");
        assert!(breaths(&slur).iter().all(|(_, b)| *b > 0.5), "the breath went away");
        player.play(note(67, false));
        let tongued = run(&mut player, 0.2);
        assert_eq!(keys(&tongued), "- +67");
        assert!(breaths(&tongued)[0].1 == 0.0);
        player.release(0.05, 0.0);
        let end = run(&mut player, 0.2);
        assert_eq!((keys(&end).as_str(), breaths(&end).last().unwrap().1), ("-", 0.0));
        assert!(player.sounding().is_none() && run(&mut player, 0.1).is_empty());
    }

    #[test]
    fn vibrato_comes_late_and_no_two_notes_are_the_same() {
        let mut player = Player::new(Manner { vibrato_cents: 30.0, ..Manner::default() }, 1);
        player.looseness = 0.0;
        let mut bends = |seconds: f32| {
            let of = |(t, v): (f32, Value)| match v {
                Value::BendAdd(b) => Some((t, b)),
                _ => None,
            };
            player.play(note(60, false));
            let values: Vec<(f32, f32)> = run(&mut player, seconds).into_iter().filter_map(of).collect();
            player.release(0.05, 0.0);
            run(&mut player, 0.2);
            values
        };
        let [a, b] = [bends(2.0), bends(2.0)];
        let widest = |from: f32, to: f32| {
            a.iter().filter(|(t, _)| (from..to).contains(t)).fold(0.0f32, |m, (_, b)| m.max(b.abs()))
        };
        assert!(widest(0.0, 0.25) < 0.06 && widest(1.5, 2.0) > 0.2, "{} {}", widest(0.0, 0.25), widest(1.5, 2.0));
        assert_ne!(a, b);
    }

    #[test]
    fn a_change_of_sound_starts_the_note_again() {
        let mut player = Player::new(Manner::default(), 1);
        player.play(note(60, false));
        run(&mut player, 0.3);
        player.again();
        assert_eq!(keys(&run(&mut player, 0.1)), "+60");
        // At rest there is nothing to start.
        player.release(0.05, 0.0);
        run(&mut player, 0.3);
        player.again();
        assert!(run(&mut player, 0.1).is_empty());
    }

    #[test]
    fn a_melody_is_moved_to_where_the_instrument_plays_it() {
        let library = Library::factory();
        let of = |id: &str| Manner::of(library.find(id).unwrap().1);
        let melody = [66u8, 71, 76, 83, 85];
        for (id, octaves) in [("flute", 0), ("trumpet", -12), ("bassoon", -24)] {
            assert_eq!(of(id).octaves(melody.into_iter()), octaves, "{id}");
        }
        assert_eq!((of("flute").fold(52), of("trumpet").fold(90)), (64, 78));
        // Every sound that comes with DigiWinds has a range to play in.
        for sound in library.listed() {
            let manner = Manner::of(sound);
            assert!(manner.high >= manner.low + 12, "{}", sound.id);
        }
    }
}
