//! One card for any sound: everything we can measure about how it plays, each with the value at
//! which it becomes a fault. Judging a sound and searching for a better one use the same card.
//!
//! It exists because of what separate measures did: a search gives away whatever its score leaves
//! out. It is still no judgement by ear.

use super::fit::{score, Target};
use super::note::{measure, noise_swing_db, rms, yin, Spectrum};
use super::par;
use super::phrase::slur_reference;
use super::stability::{scan_notes, Stability};
use super::transient::median;
use super::wgfit::{dies_alone, sounds_alone, HELPED_BREATHS};
use super::Recorded;
use crate::instrument::waveguide::Exciter;
use crate::render::Model;
use crate::synth::midi_hz;
use crate::{Instrument, Rig};

const SR: f32 = 48_000.0;
/// The harmonic shape is compared up to here, and the energy above it up to [`TOP_HZ`].
pub const TONE_HZ: f32 = 8000.0;
pub const TOP_HZ: f32 = 16_000.0;
/// Every tone is heard at these breaths.
pub const BREATHS: [u8; 9] = [20, 30, 45, 60, 75, 90, 105, 118, 127];
const SETTLE_S: f32 = 0.6;
const MEASURE_S: f32 = 0.3;
/// Quieter than this against the whole tone, the top is not heard.
const TOP_FLOOR_DB: f32 = -60.0;
/// Near the limiter of the waveguides and the output guard.
const NEAR_FULL: f32 = 0.85;
const LOUD_BREATH: u8 = 105;
/// A note that does not sound counts as this far off.
const SILENT_DB: f32 = 40.0;

/// What a sound does at one note and breath.
#[derive(Debug, Clone)]
pub struct Heard {
    pub spectrum: Spectrum,
    pub peak: f32,
}

impl Heard {
    pub fn level_db(&self) -> f32 {
        10.0 * self.spectrum.harmonic_power().max(1e-20).log10()
    }

    /// Octaves: log2 of the centre of the spectrum in Hz, up to [`TONE_HZ`].
    pub fn brightness(&self) -> f32 {
        brightness(&self.spectrum.harmonics, self.spectrum.f0)
    }

    fn top_db(&self) -> f32 {
        top_db(&self.spectrum)
    }
}

pub fn brightness(harmonics: &[f32], f0: f32) -> f32 {
    let audible = || harmonics.iter().enumerate().map(|(k, a)| ((k + 1) as f32 * f0, a)).take_while(|h| h.0 < TONE_HZ);
    let total: f32 = audible().map(|(_, a)| a).sum();
    (audible().map(|(hz, a)| hz * a).sum::<f32>() / total.max(1e-20)).max(1.0).log2()
}

/// Level of what lies above [`TONE_HZ`], against the whole tone.
fn top_db(s: &Spectrum) -> f32 {
    let above = (TONE_HZ / s.f0) as usize;
    let top: f32 = s.harmonics.iter().skip(above).map(|a| a * a * 0.5).sum();
    (10.0 * (top / s.harmonic_power().max(1e-20)).max(1e-20).log10()).max(TOP_FLOOR_DB)
}

/// One note at every breath of [`BREATHS`]; `None` where it does not sound, or not that note.
pub type Row = [Option<Heard>; BREATHS.len()];

fn hear(rig: &mut Rig, note: u8, breath: u8) -> Option<Heard> {
    rig.reset();
    rig.midi(0xb0, 2, breath);
    let mut lead = vec![0.0; (0.01 * SR) as usize];
    rig.render(&mut lead);
    rig.midi(0x90, note, 100);
    let mut x = vec![0.0; ((SETTLE_S + MEASURE_S) * SR) as usize];
    rig.render(&mut x);
    let steady = &x[(SETTLE_S * SR) as usize..];
    let hz = midi_hz(f32::from(note));
    let f0 = yin(steady.get(..8192)?, SR).filter(|f0| (12.0 * (f0 / hz).log2()).abs() < 1.5)?;
    if rms(steady) < 1e-4 {
        return None;
    }
    let peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    let noise_swing_db = noise_swing_db(steady, SR, f0);
    Some(Heard { spectrum: Spectrum { noise_swing_db, ..measure(steady, SR, f0, TOP_HZ) }, peak })
}

/// Without room, which would blur every measure alike.
fn plain(model: &Model) -> Model {
    let mut model = model.clone();
    match &mut model {
        Model::Spectral(p) => p.room = 0.0,
        Model::Waveguide(p) => p.room = 0.0,
        Model::Hybrid(p) => (p.room, p.wg.room, p.sp.room) = (0.0, 0.0, 0.0),
        Model::Synth(p) => (p.chorus_mix, p.delay_mix, p.hall_mix) = (0.0, 0.0, 0.0),
        Model::Ewi { .. } => {}
    }
    model
}

fn rig(model: &Model) -> Rig {
    let mut rig = Rig::new(SR);
    rig.override_model(model.clone());
    rig
}

fn row(rig: &mut Rig, note: u8) -> Row {
    BREATHS.map(|breath| hear(rig, note, breath))
}

/// The notes a sound is judged on: the range of its instrument, or three octaves around its middle.
pub fn range(model: &Model, ref_note: u8) -> (u8, u8) {
    let known = match model {
        Model::Waveguide(p) => (p.low_note, p.high_note),
        Model::Hybrid(p) => (p.wg.low_note, p.wg.high_note),
        _ => (0, 0),
    };
    if known.0 < known.1 {
        known
    } else {
        (ref_note.saturating_sub(18).max(24), (ref_note + 18).min(108))
    }
}

/// How a recorded attack begins, the median over the notes of a dynamic.
#[derive(Debug, Clone, Copy)]
struct Attack {
    rise_ms: f32,
    surge_db: f32,
    bright_db: f32,
    click_db: f32,
}

/// What a sound should be like: recordings of the instrument, and a sound whose answer to breath
/// feels right. Either may be missing; what it would have judged is then left out.
#[derive(Debug, Clone, Default)]
pub struct Reference {
    pub targets: Vec<Target>,
    /// Soft, middle, loud.
    attacks: [Option<Attack>; 3],
    /// Of steps, leaps and octaves, in dB.
    pub(super) slur_dips: Option<[f32; 3]>,
    pub like: Vec<(u8, Row)>,
    /// How much more or less than one a line counts: what the ear says matters.
    pub weights: Vec<(String, f32)>,
}

const SWELLED_MS: f32 = 200.0;
/// An attack further off than this is another fault, and counted as that.
const ATTACK_MOST_DB: f32 = 12.0;

fn loudness(dynamic: &str) -> Option<usize> {
    match dynamic {
        "ppp" | "pp" | "p" => Some(0),
        "mp" | "mf" => Some(1),
        "f" | "ff" | "fff" => Some(2),
        _ => None,
    }
}

impl Reference {
    /// `like` with its id: slurs are compared with the recorded ones of that instrument.
    pub fn new(recorded: &[Recorded], like: Option<(&str, &Model)>, range: (u8, u8)) -> Self {
        let inside: Vec<&Recorded> = recorded.iter().filter(|r| (range.0..=range.1).contains(&r.note.midi())).collect();
        let attacks = std::array::from_fn(|slot| {
            let of = inside.iter().filter(|r| loudness(r.dynamic) == Some(slot)).filter_map(|r| r.onset);
            // A note swelled in shows the player's breath, not how the instrument speaks.
            let of: Vec<_> = of.filter(|o| o.rise_ms < SWELLED_MS).collect();
            (of.len() >= 3).then(|| Attack {
                rise_ms: median(of.iter().map(|o| o.rise_ms)),
                surge_db: median(of.iter().map(|o| o.surge_db)),
                bright_db: median(of.iter().map(|o| o.bright_db)),
                click_db: median(of.iter().map(|o| o.click_db)),
            })
        });
        let notes: Vec<u8> = (range.0..=range.1).collect();
        let rows = |model: &Model| {
            let model = plain(model);
            notes.iter().copied().zip(par::map(&notes, |&n| row(&mut rig(&model), n))).collect()
        };
        Self {
            targets: inside.iter().map(|r| r.target()).collect(),
            attacks,
            slur_dips: like.and_then(|(id, _)| slur_reference(id)).map(|r| r.map(|(_, dip)| dip)),
            like: like.map(|(_, model)| rows(model)).unwrap_or_default(),
            weights: Vec::new(),
        }
    }
}

/// Which notes a card is made from: all for a verdict, some while searching.
#[derive(Debug, Clone)]
pub struct Plan {
    /// Notes whose tone is compared.
    pub tones: Vec<u8>,
    /// Notes that are played in every way.
    pub played: Vec<u8>,
}

/// `count` of `all`, evenly, from the middles of equal parts.
fn spread(all: &[u8], count: usize) -> Vec<u8> {
    let count = count.min(all.len());
    (0..count).map(|i| all[(2 * i + 1) * all.len() / (2 * count)]).collect()
}

impl Plan {
    pub fn new(reference: &Reference, range: (u8, u8), tones: usize, played: usize) -> Self {
        let all: Vec<u8> = (range.0..=range.1).collect();
        let mut recorded: Vec<u8> = reference.targets.iter().map(|t| t.note).collect();
        recorded.sort_unstable();
        recorded.dedup();
        let source = if recorded.is_empty() { &all } else { &recorded };
        Self { tones: spread(source, tones), played: spread(&all, played) }
    }

    /// Every recorded note, or every third; every `step`th is played.
    pub fn full(reference: &Reference, range: (u8, u8), step: u8) -> Self {
        let tones = if reference.targets.is_empty() { usize::from(range.1 - range.0) / 3 + 1 } else { usize::MAX };
        let played = (range.0..=range.1).step_by(step.max(1).into()).collect();
        Self { played, ..Self::new(reference, range, tones, 0) }
    }
}

/// The keys of all lines a card can have.
pub const LINES: [&str; 28] = [
    "tone",
    "soft to loud",
    "breath of the recordings",
    "above 8 kHz",
    "noise",
    "noise in pulses",
    "level at each breath",
    "brightness at each breath",
    "at the limiter",
    "sounds only with help",
    "wrong or silent",
    "speaks late",
    "out of tune",
    "warbles",
    "rough",
    "quieter blown harder",
    "shifts when blown harder",
    "steps to the next note",
    "off the note in a swell",
    "jumps in a swell",
    "slurs missed",
    "repeats missed",
    "starts missed",
    "dips in slurs",
    "attack loudness",
    "attack time",
    "attack harshness",
    "click",
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Line {
    pub key: &'static str,
    pub unit: &'static str,
    /// What it measures; 0 is best.
    pub value: f32,
    /// A sound that reaches this has a fault worth mending.
    pub limit: f32,
    /// 1 at the limit. Smoother than the value where that counts faults.
    pub cost: f32,
}

/// One recorded note and what the sound made of it.
#[derive(Debug, Clone, Copy)]
pub struct Matched {
    pub note: u8,
    pub dynamic: &'static str,
    pub breath: u8,
    pub distance_db: f32,
}

#[derive(Debug, Clone, Default)]
pub struct Card {
    pub lines: Vec<Line>,
    pub stability: Stability,
    /// The recorded notes, worst first.
    pub matched: Vec<Matched>,
}

impl Card {
    /// The sum over the lines: no fault may be bought with another's absence without it showing.
    /// `weights`: see [`Reference::weights`].
    pub fn cost(&self, weights: &[(String, f32)]) -> f32 {
        let weight = |key: &str| weights.iter().find(|w| w.0 == key).map_or(1.0, |w| w.1);
        self.lines.iter().map(|l| l.cost * weight(l.key)).sum()
    }

    pub fn get(&self, key: &str) -> Option<&Line> {
        self.lines.iter().find(|l| l.key == key)
    }

    fn add(&mut self, key: &'static str, unit: &'static str, limit: f32, value: f32) {
        debug_assert!(LINES.contains(&key), "{key}");
        if value.is_finite() {
            self.lines.push(Line { key, unit, value, limit, cost: (value / limit).powi(2) });
        }
    }
}

fn root_mean_square(values: impl Iterator<Item = f32>) -> f32 {
    let (sum, n) = values.fold((0.0, 0), |(sum, n), v| (sum + v * v, n + 1));
    (sum / n as f32).sqrt()
}

/// Percent of strain (see [`super::Tally`]) that is worth as much as any other limit.
const STRAIN_LIMIT: f32 = 8.0;
/// Percent of tries a fault may turn up in.
const FAULT_LIMIT: f32 = 3.0;

/// Tones are compared at this many breaths for each step of [`BREATHS`].
const BETWEEN: usize = 3;

/// The harmonics at `x` steps along [`BREATHS`], each on the way between its two levels in dB.
fn harmonics_at(row: &Row, x: f32, out: &mut Vec<f32>) -> bool {
    let (Some(low), Some(high)) = (&row[x as usize], &row[x.ceil() as usize]) else { return false };
    let level = |h: &Heard, k: usize| h.spectrum.harmonics.get(k).copied().unwrap_or(0.0).max(1e-9).ln();
    let count = low.spectrum.harmonics.len().max(high.spectrum.harmonics.len());
    out.clear();
    out.extend((0..count).map(|k| (level(low, k) + x.fract() * (level(high, k) - level(low, k))).exp()));
    true
}

fn tones(card: &mut Card, rows: &[(u8, Row)], reference: &Reference) {
    let row = |note: u8| rows.iter().find(|(n, _)| *n == note).map(|(_, r)| r);
    let targets: Vec<Target> = reference.targets.iter().filter(|t| row(t.note).is_some()).cloned().collect();
    if !targets.is_empty() {
        let breaths = (0..(BREATHS.len() - 1) * BETWEEN + 1).map(|i| i as f32 / BETWEEN as f32);
        let breath_at = |x: f32| {
            let (low, high) = (BREATHS[x as usize], BREATHS[(x.ceil()) as usize]);
            f32::from(low) + x.fract() * f32::from(high - low)
        };
        let between: Vec<(f32, f32)> = breaths.map(|x| (breath_at(x), x)).collect();
        let (cost, matches) = score(&targets, TONE_HZ, between.iter().map(|b| b.0), |t, breath, out| {
            let x = between.iter().find(|b| b.0 == breath).map_or(0.0, |b| b.1);
            row(t.note).is_some_and(|row| harmonics_at(row, x, out))
        });
        card.add("tone", "dB", 3.0, cost.shape_db);
        card.add("soft to loud", "dB", 2.0, cost.level_db);
        card.add("breath of the recordings", "of 127", 25.0, cost.unusual_breath);
        let heard = |i: usize| {
            let far = |j: &usize| (f32::from(BREATHS[*j]) - matches[i].breath).abs();
            let j = (0..BREATHS.len()).min_by(|a, b| far(a).total_cmp(&far(b)))?;
            row(targets[i].note)?[j].as_ref()
        };
        let pairs = || targets.iter().enumerate().filter_map(|(i, t)| Some((&t.spectrum, heard(i)?)));
        card.add("above 8 kHz", "dB", 8.0, root_mean_square(pairs().map(|(r, h)| top_db(r) - h.top_db())));
        // Less noise than a recording made in a room is no fault.
        let noise = |r: &Spectrum, h: &Heard| (h.spectrum.noise_to_tone_db() - r.noise_to_tone_db()).max(0.0);
        card.add("noise", "dB", 6.0, root_mean_square(pairs().map(|(r, h)| noise(r, h))));
        // Nor is noise that is steadier than the recorded.
        let swing = |r: &Spectrum, h: &Heard| Some((h.spectrum.noise_swing_db? - r.noise_swing_db?).max(0.0));
        card.add("noise in pulses", "dB", 6.0, root_mean_square(pairs().filter_map(|(r, h)| swing(r, h))));
        card.matched = targets
            .iter()
            .zip(&matches)
            .map(|(t, m)| Matched {
                note: t.note,
                dynamic: t.dynamic,
                breath: m.breath as u8,
                distance_db: m.distance_db,
            })
            .collect();
        card.matched.sort_by(|a, b| b.distance_db.total_cmp(&a.distance_db));
    }
    if !reference.like.is_empty() {
        let like = |note: u8| reference.like.iter().find(|(n, _)| *n == note).map(|(_, r)| r);
        // Where the other sound is silent there is nothing to follow.
        let pairs = || {
            let both = |(n, r): &'_ (u8, Row)| like(*n).map(|l| (l.clone(), r.clone()));
            rows.iter().filter_map(both).flat_map(|(l, r)| l.into_iter().zip(r)).filter_map(|(l, r)| Some((l?, r)))
        };
        let off = |l: &Heard, r: Option<Heard>, f: fn(&Heard) -> f32, lost: f32| r.map_or(lost, |r| f(&r) - f(l));
        let level = pairs().map(|(l, r)| off(&l, r, Heard::level_db, SILENT_DB));
        card.add("level at each breath", "dB", 4.0, root_mean_square(level));
        let bright = pairs().map(|(l, r)| 12.0 * off(&l, r, Heard::brightness, 1.0));
        card.add("brightness at each breath", "semitones", 5.0, root_mean_square(bright));
    }
    let loud = || {
        let of = |(_, r): &'_ (u8, Row)| r.clone();
        rows.iter().flat_map(of).zip(BREATHS.iter().cycle()).filter(|(_, b)| **b >= LOUD_BREATH).filter_map(|(h, _)| h)
    };
    let near = loud().filter(|h| h.peak > NEAR_FULL).count();
    card.add("at the limiter", "%", 5.0, 100.0 * near as f32 / loud().count().max(1) as f32);
}

/// `done`: how much of the plan has been played. Until all is, the lines are a lower bound.
fn playing(card: &mut Card, reference: &Reference, done: f32) {
    let s = std::mem::take(&mut card.stability);
    for (key, t) in s.tallies() {
        let strain = 100.0 * t.strain / t.tried.max(1) as f32;
        let cost = done * (strain / STRAIN_LIMIT).powi(2);
        card.lines.push(Line { key, unit: "%", value: 100.0 * t.share(), limit: FAULT_LIMIT, cost });
    }
    if let Some(dips) = reference.slur_dips {
        card.add("dips in slurs", "dB", 6.0, s.dip_error_db(dips));
    }
    let slot = |breath: u8| usize::from(breath > 55) + usize::from(breath > 105);
    let attacks = || {
        let sounding = s.held.iter().filter(|h| !h.silent());
        sounding.filter_map(|h| Some((h.onset?, reference.attacks[slot(h.breath)]?)))
    };
    let most = |db: f32| db.clamp(-ATTACK_MOST_DB, ATTACK_MOST_DB);
    card.add("attack loudness", "dB", 3.0, root_mean_square(attacks().map(|(a, r)| most(a.surge_db - r.surge_db))));
    // Faster or slower, by octaves; under 10 ms all are immediate.
    let rise = |ms: f32| ms.max(10.0).log2();
    card.add(
        "attack time",
        "octaves",
        1.5,
        root_mean_square(attacks().map(|(a, r)| rise(a.rise_ms) - rise(r.rise_ms))),
    );
    let harsh = |a: f32, r: f32| most((a - r.max(0.0)).max(0.0));
    card.add("attack harshness", "dB", 3.0, root_mean_square(attacks().map(|(a, r)| harsh(a.bright_db, r.bright_db))));
    card.add("click", "dB", 6.0, root_mean_square(attacks().map(|(a, r)| harsh(a.click_db, r.click_db))));
    card.stability = s;
}

/// Judges a sound, on all processors.
pub fn judge(model: &Model, reference: &Reference, plan: &Plan, range: (u8, u8)) -> Card {
    let model = plain(model);
    let mut card = Card::default();
    let rows = plan.tones.iter().copied().zip(par::map(&plan.tones, |&n| row(&mut rig(&model), n)));
    tones(&mut card, &rows.collect::<Vec<_>>(), reference);
    helped(&mut card, &model, plan);
    let scans = par::map(&plan.played, |&n| scan_notes(&mut rig(&model), &[n], range));
    scans.into_iter().for_each(|s| card.stability.merge(s));
    playing(&mut card, reference, 1.0);
    card
}

/// The cost of a candidate, on this thread. Gives up once it is above `bound`.
pub fn candidate(model: &Model, reference: &Reference, plan: &Plan, range: (u8, u8), bound: f32) -> Card {
    let model = plain(model);
    let mut rig = rig(&model);
    let mut card = Card::default();
    let rows: Vec<(u8, Row)> = plan.tones.iter().map(|&n| (n, row(&mut rig, n))).collect();
    tones(&mut card, &rows, reference);
    if card.cost(&reference.weights) > bound {
        return card;
    }
    helped(&mut card, &model, plan);
    let mut heard = Stability::default();
    for (i, &note) in plan.played.iter().enumerate() {
        heard.merge(scan_notes(&mut rig, &[note], range));
        let done = (i + 1) as f32 / plan.played.len() as f32;
        let mut now = Card { stability: heard.clone(), ..card.clone() };
        playing(&mut now, reference, done);
        if done == 1.0 || now.cost(&reference.weights) > bound {
            return now;
        }
    }
    card
}

/// Lips and reeds may be helped to start, but must then sound by themselves.
fn helped(card: &mut Card, model: &Model, plan: &Plan) {
    if let Model::Waveguide(p) = model {
        if p.exciter == Exciter::Lips && !plan.played.is_empty() {
            let silent = plan.played.iter().filter(|&&n| !sounds_alone(p, n)).count();
            card.add("sounds only with help", "%", 10.0, 100.0 * silent as f32 / plan.played.len() as f32);
        }
        if matches!(p.exciter, Exciter::Reed | Exciter::DoubleReed) && p.seed > 0.0 && !plan.played.is_empty() {
            let dead: usize = plan.played.iter().map(|&n| dies_alone(p, n)).sum();
            let tried = plan.played.len() * HELPED_BREATHS.len();
            card.add("sounds only with help", "%", 10.0, 100.0 * dead as f32 / tried as f32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrument::waveguide::WG_TRUMPET;
    use crate::instrument::{WgProfile, TRUMPET};

    /// The trumpet as it is, beside one with a fault: the card must name the fault, and a search that
    /// uses the card must be able to give up on it early.
    #[test]
    fn the_card_names_a_fault_and_a_search_gives_up_on_it() {
        let range = (WG_TRUMPET.low_note, WG_TRUMPET.high_note);
        let like = Model::Spectral(Box::new(TRUMPET));
        let reference = Reference::new(&[], Some(("trumpet", &like)), range);
        let plan = Plan { tones: vec![60, 70], played: vec![60, 70] };
        let of = |p: WgProfile| judge(&Model::Waveguide(Box::new(p)), &reference, &plan, range);
        let good = of(WG_TRUMPET);
        assert!(good.get("tone").is_none(), "nothing was recorded");
        assert!(good.cost(&[]) < 15.0, "{:?}", good.lines);
        assert!(good.lines.iter().all(|l| LINES.contains(&l.key)));

        let mut sharp = WG_TRUMPET;
        sharp.tune.iter_mut().for_each(|t| *t += 45.0);
        let loud = WgProfile { gain: 4.0 * WG_TRUMPET.gain, ..WG_TRUMPET };
        for (faulty, line) in [(sharp, "out of tune"), (loud, "at the limiter")] {
            let card = of(faulty);
            let (is, was) = (card.get(line).unwrap(), good.get(line).unwrap());
            assert!(is.value > is.limit && was.value <= was.limit, "{line}: {was:?} -> {is:?}");
            assert!(card.cost(&[]) > 2.0 * good.cost(&[]), "{line}");
        }
        let loud = Model::Waveguide(Box::new(loud));
        let bound = good.cost(&[]);
        let stopped = candidate(&loud, &reference, &plan, range, bound);
        assert!(stopped.cost(&[]) > bound && stopped.stability.held.is_empty(), "the notes need not be played");
        let ignored = [("at the limiter".to_string(), 0.0)];
        assert!(stopped.cost(&ignored) < stopped.cost(&[]));
    }
}
