//! What can be told of a waveguide without playing it: which notes will speak late or in another
//! register, and how far a slur will dip. Both come from equations of the loop and hold no fitted
//! numbers. A search asks them first ([`shortfall`]) and has less to look for ([`solve_slurs`]).

use super::stability::late_ms;
use crate::instrument::waveguide::{loss_per_trip, Exciter, Mode, Registers};
use crate::instrument::{WaveguideInstrument, WgProfile};
use crate::synth::midi_hz;

const SR: f32 = 48_000.0;
/// The breaths of the held notes of [`super::stability`].
pub const BREATHS: [u8; 5] = [25, 45, 70, 95, 120];
/// A note grows from the noise of the breath to about its full strength by this much (as a natural
/// logarithm).
const GROWS_BY: f32 = 3.0;
/// No note counts for more than this many times its need.
const WORST: f32 = 2.0;

/// The profile without what wavers: its registers are asked for, not its sound.
fn still(p: &WgProfile) -> WgProfile {
    WgProfile { jitter_cents: 0.0, jitter_pressure: 0.0, room: 0.0, ..*p }
}

/// Growth per second with which a note speaks in time.
pub fn needed_growth(note: u8) -> f32 {
    1000.0 * GROWS_BY / late_ms(note)
}

/// The registers of each note at each of `breaths`; `None` for models that have no equation.
pub fn registers(p: &WgProfile, notes: &[u8], breaths: &[u8]) -> Option<Vec<(u8, u8, Registers)>> {
    let mut inst = WaveguideInstrument::new(SR, &still(p));
    let all = notes.iter().flat_map(|&n| breaths.iter().map(move |&b| (n, b)));
    all.map(|(n, b)| Some((n, b, inst.registers(n, b)?))).collect()
}

/// How much growth the notes lack, as a share of what they need: 0 = all will speak in time.
pub fn shortfall(p: &WgProfile, notes: &[u8]) -> Option<f32> {
    let all = registers(p, notes, &BREATHS)?;
    let lacks = |(note, _, r): &(u8, u8, Registers)| {
        let need = needed_growth(*note);
        r.own.map_or(WORST, |m| ((need - m.growth) / need).clamp(0.0, WORST))
    };
    Some(all.iter().map(lacks).sum::<f32>() / all.len().max(1) as f32)
}

/// Growth of the notes a slur leads to, at a soft and a full breath, as the stability scan slurs.
const SLUR_BREATHS: [u8; 2] = [45, 90];
const STEPS: usize = 200;
const DB_PER_NEPER: f32 = 8.686;

/// Lowest level (dB) of a slur to a note of this frequency and growth. The amplitude grows until it is
/// 1, and loses what the moving key takes: ȧ/a = g·(1 − a²) + trips·ln(1 − loss·4t(1 − t)).
fn dip_db(p: &WgProfile, loss: f32, lasts_ms: f32, hz: f32, growth: f32) -> f32 {
    let loss = loss_per_trip(p, loss, hz);
    // The period of a cylinder is two round trips.
    let trips = if p.apex_hz > 0.0 { hz } else { 2.0 * hz };
    let dt = lasts_ms / 1000.0 / STEPS as f32;
    let (mut a, mut lowest) = (0.0f32, 0.0f32);
    for i in 0..STEPS {
        let t = i as f32 / STEPS as f32;
        let leak = (1.0 - loss * 4.0 * t * (1.0 - t)).max(1e-6).ln();
        a += dt * (growth * (1.0 - (2.0 * a).exp()) + trips * leak);
        lowest = lowest.min(a);
    }
    DB_PER_NEPER * lowest
}

/// Fields that [`solve_slurs`] works out.
pub const SLUR_FIELDS: [&str; 2] = ["key_loss", "leap_loss"];
/// No slur is meant to dip further: below −20 dB it is heard as a new attack, and a note may differ from
/// the equation by some dB.
const DEEPEST_DB: f32 = -13.0;
const MOST_LOSS: f32 = 0.98;

/// Can the losses of slurs be worked out? On single reeds the equation is right within 1 to 3 dB. On
/// double reeds, flutes and brass something else makes much of the dip. So it does at octaves.
pub fn slurs_are_known(p: &WgProfile) -> bool {
    p.exciter == Exciter::Reed && !p.vented()
}

/// `p` with the losses of steps and leaps at which half of the slurs to `notes` dip further than
/// `recorded` (steps, leaps, octaves), and none too far.
pub fn solve_slurs(p: &WgProfile, recorded: [f32; 3], notes: &[u8]) -> WgProfile {
    let Some(known) = registers(p, notes, &SLUR_BREATHS).filter(|_| slurs_are_known(p)) else { return *p };
    let own = |(note, _, r): &(u8, u8, Registers)| {
        let growth = r.own.map_or(0.0, |Mode { growth, .. }| growth.max(0.0));
        (midi_hz(f32::from(*note)), growth)
    };
    let to: Vec<(f32, f32)> = known.iter().map(own).collect();
    let solve = |lasts_ms: f32, wanted: f32| {
        let (mut low, mut high) = (0.0, MOST_LOSS);
        for _ in 0..12 {
            let loss = 0.5 * (low + high);
            let mut dips: Vec<f32> = to.iter().map(|&(hz, g)| dip_db(p, loss, lasts_ms, hz, g)).collect();
            dips.sort_by(f32::total_cmp);
            if dips.first().is_some_and(|d| *d < DEEPEST_DB) || dips.get(dips.len() / 2).is_some_and(|d| *d < wanted) {
                high = loss;
            } else {
                low = loss;
            }
        }
        low
    };
    WgProfile { key_loss: solve(p.slur_ms, recorded[0]), leap_loss: solve(p.leap_ms, recorded[1]), ..*p }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::median;
    use crate::analysis::note::rms;
    use crate::analysis::stability::trace_slur;
    use crate::instrument::waveguide::{WG_ALTO_SAX, WG_CLARINET, WG_FLUTE, WG_OBOE, WG_PROFILES, WG_TRUMPET};

    /// The equation against the engine itself: the level of a note that builds up from almost nothing
    /// must rise as fast as foretold, whatever drives the tube.
    #[test]
    fn a_weak_note_grows_as_foretold() {
        // The last number: how far below its full level a note is measured. The louder brass gets, the
        // faster it grows, so there the beginning is what counts.
        let cases = [
            (WG_CLARINET, 57u8, 20, 40.0),
            (WG_ALTO_SAX, 70, 45, 40.0),
            (WG_OBOE, 74, 20, 40.0),
            (WG_FLUTE, 66, 45, 40.0),
            (WG_TRUMPET, 64, 90, 50.0),
        ];
        for (p, note, breath, weak) in cases {
            // The breath comes on gently, or its own jolt would hide the beginning.
            let bare = WgProfile {
                seed: 0.0,
                buzz: 0.0,
                voicing_ms: 0.0,
                accent: 0.0,
                scoop_cents: 0.0,
                turbulence: 1e-5,
                tongue_noise: 0.0,
                tongue_ms: 20.0,
                air: 0.0,
                ..still(&p)
            };
            let mut inst = WaveguideInstrument::new(SR, &bare);
            let mode = inst.registers(note, breath).and_then(|r| r.own).expect("a register of its own");
            inst.perf.midi(0xb0, 2, breath);
            inst.perf.midi(0x90, note, 100);
            let window = (3.0 * SR / midi_hz(f32::from(note))) as usize;
            let levels: Vec<f32> = (0..(1.5 * SR) as usize / window)
                .map(|_| {
                    let mut x = vec![0.0; window];
                    inst.render(&mut x);
                    DB_PER_NEPER * rms(&x).max(1e-9).ln()
                })
                .collect();
            let full = median(levels[levels.len() - 20..].iter().copied());
            // Where it last lies this far below: still weak, but not before the breath has come on.
            let blown = (0.03 * SR) as usize / window;
            let last = |below: f32| levels.iter().rposition(|l| *l < full - below).expect("it begins weaker");
            let (from, to) = (last(weak).max(blown), last(weak - 20.0));
            let seconds = (to - from) as f32 * window as f32 / SR;
            let heard = (levels[to] - levels[from]) / DB_PER_NEPER / seconds;
            assert!((heard / mode.growth - 1.0).abs() < 0.3, "{} {note}: {heard} per second, not {mode:?}", p.id);
        }
    }

    #[test]
    fn knows_where_the_octave_wins_and_what_speaks_late() {
        let leads = |p: &WgProfile, note: u8| {
            let r = registers(p, &[note], &[70]).expect("known")[0].2;
            let (own, rival) = (r.own.expect("own"), r.rival.expect("rival"));
            (rival.growth > own.growth).then_some(rival.hz / midi_hz(f32::from(note)))
        };
        assert!(leads(&WG_ALTO_SAX, 50).is_some_and(|times| (1.9..2.1).contains(&times)));
        assert_eq!(leads(&WG_ALTO_SAX, 74), None);
        assert_eq!(leads(&WG_CLARINET, 52), None);
        // Blown softly, the lowest notes of this flute speak late; those of the clarinet do not.
        assert!(shortfall(&WG_FLUTE, &[60, 62]).expect("known") > 0.02);
        assert_eq!(shortfall(&WG_CLARINET, &[52, 60]), Some(0.0));
    }

    #[test]
    fn every_exciter_with_an_equation_has_its_notes() {
        for p in WG_PROFILES {
            for (note, breath, r) in registers(p, &[p.low_note + 5, p.high_note - 5], &[80]).expect("known") {
                assert!(r.own.is_some_and(|m| m.growth > 0.0), "{} {note} at {breath}: {r:?}", p.id);
            }
        }
    }

    #[test]
    fn solved_slurs_dip_as_recorded() {
        let p = WgProfile { key_loss: 0.9, leap_loss: 0.9, ..WG_CLARINET };
        let notes: Vec<u8> = (p.low_note..=p.high_note).step_by(3).collect();
        let p = solve_slurs(&p, [-2.5, -8.0, -4.0], &notes);
        let mut inst = WaveguideInstrument::new(SR, &still(&p));
        let slurs = || (54..80).step_by(4).flat_map(|n| SLUR_BREATHS.map(|b| (n, b)));
        let mut dips = |by: u8| median(slurs().map(|(n, b)| trace_slur(&mut inst, n, n + by, b).1));
        let (step, leap) = (dips(2), dips(5));
        assert!((step + 2.5).abs() < 2.0 && (leap + 8.0).abs() < 3.0, "{step} {leap}");
        let flute = solve_slurs(&WG_FLUTE, [-2.5, -8.0, -4.0], &[70]);
        assert_eq!(flute, WG_FLUTE, "its slurs are not known");
    }
}
