//! How a render differs from a recording of the same notes. Each measure stays separate: they are
//! not one score, and none of them is a judgement by ear.

use digiwinds_core::analysis::card::{judge, range, Card, Plan, Reference};
use digiwinds_core::analysis::foresight;
use digiwinds_core::analysis::note::Note;
use digiwinds_core::analysis::stability::Start;
use digiwinds_core::analysis::{median, scan_stability, shape_distance, Recorded};
use digiwinds_core::instrument::waveguide::{Mode, Registers};
use digiwinds_core::render::Model;
use digiwinds_core::synth::midi_hz;
use digiwinds_core::{EngineKind, Rig};
use serde_json::{json, Map, Value};

use crate::library::{Library, Sound};

/// Harmonics above this are not compared.
pub const MAX_HZ: f32 = 8000.0;

pub fn mean(values: impl Iterator<Item = f32>) -> f32 {
    let (sum, n) = values.fold((0.0, 0), |(sum, n), v| (sum + v, n + 1));
    sum / n.max(1) as f32
}

/// The range of the note levels.
pub fn level_span(notes: &[Note]) -> f32 {
    let levels = || notes.iter().map(|n| n.spectrum.level_db);
    levels().fold(f32::MIN, f32::max) - levels().fold(f32::MAX, f32::min)
}

/// Note by note against the reference. `None` when the notes do not correspond: a measure of
/// unrelated notes would look like a result.
pub fn measure(notes: &[Note], reference: &[Note]) -> Option<Value> {
    if notes.is_empty() || notes.len() != reference.len() {
        return None;
    }
    let pairs = || notes.iter().zip(reference);
    let harmonic = mean(pairs().map(|(a, b)| shape_distance(&a.spectrum, &b.spectrum, MAX_HZ)));
    harmonic.is_finite().then(|| {
        json!({
            "harmonicDistanceDb": harmonic,
            "pitchErrorCents": mean(pairs().map(|(a, b)| (a.pitch - b.pitch).abs() * 100.0)),
            "attackDifferenceMs": mean(pairs().map(|(a, b)| (a.attack_ms - b.attack_ms).abs())),
            "levelSpanDifferenceDb": level_span(notes) - level_span(reference),
        })
    })
}

/// Scorecards side by side: a row for each line, a column for each sound. A value at its limit is a
/// fault worth mending; what is not listed was not measured, for want of a reference.
pub fn table(judged: &[(String, Card)], weights: &[(String, f32)]) -> Value {
    const WORST: usize = 5;
    let keys = judged.iter().map(|(_, c)| &c.lines).max_by_key(|l| l.len()).into_iter().flatten();
    let lines: Vec<Value> = keys
        .map(|line| {
            let values: Vec<Option<f32>> = judged.iter().map(|(_, c)| c.get(line.key).map(|l| l.value)).collect();
            json!({ "what": line.key, "unit": line.unit, "limit": line.limit, "values": values })
        })
        .collect();
    let sounds: Vec<Value> = judged
        .iter()
        .map(|(name, card)| {
            // The costliest first: where to begin.
            let mut costly: Vec<_> = card.lines.iter().filter(|l| l.cost > 1.0 || l.value > l.limit).collect();
            costly.sort_by(|a, b| b.cost.total_cmp(&a.cost));
            let worst: Vec<Value> = (card.matched.iter().take(WORST))
                .map(|m| json!({ "note": m.note, "dynamic": m.dynamic, "breath": m.breath, "toneDb": m.distance_db }))
                .collect();
            json!({
                "sound": name,
                "cost": card.cost(weights),
                "beyondLimit": costly.iter().map(|l| l.key).collect::<Vec<_>>(),
                "worstNotes": worst,
            })
        })
        .collect();
    json!({ "sounds": sounds, "lines": lines })
}

/// The sound whose answer to breath a modelled one is held against: the spectral sound of its
/// instrument, which was fitted to players.
pub fn followed<'a>(library: &'a Library, sound: &Sound) -> Option<&'a Sound> {
    let modelled = matches!(sound.engine(), EngineKind::Waveguide | EngineKind::Hybrid);
    modelled.then(|| library.of(EngineKind::Spectral, sound.family())).flatten().map(|(_, s)| s)
}

/// The card of one sound, as [`table`] shows it, playing every `step`th note of its range.
pub fn card(library: &Library, sound: &Sound, recorded: &[Recorded], step: u8) -> Value {
    let range = range(&sound.model, sound.ref_note);
    let like = followed(library, sound).map(|s| (s.instrument.as_str(), &s.model));
    let reference = Reference::new(recorded, like, range);
    let card = judge(&sound.model, &reference, &Plan::full(&reference, range, step), range);
    let mut out = table(&[(sound.name.clone(), card)], &[]);
    out["range"] = json!([range.0, range.1]);
    out["recordedNotes"] = json!(reference.targets.len());
    out
}

/// Which register each note of a waveguide starts in, and how fast, worked out without playing it. For
/// every `step`th note and some breaths: its growth per second, what it needs to speak in time, and the
/// fastest other register. `None` where there is no equation for it.
pub fn registers(model: &Model, step: u8) -> Option<Value> {
    let Model::Waveguide(p) = model else { return None };
    let notes: Vec<u8> = (p.low_note..=p.high_note).step_by(step.max(1).into()).collect();
    let found = foresight::registers(p, &notes, &foresight::BREATHS)?;
    let growth = |m: Option<Mode>| m.map_or(f32::NEG_INFINITY, |m| m.growth);
    let share = |f: &dyn Fn(u8, &Registers) -> bool| {
        100.0 * found.iter().filter(|(n, _, r)| f(*n, r)).count() as f32 / found.len().max(1) as f32
    };
    let rows = notes.iter().map(|&note| {
        let of = || found.iter().filter(move |f| f.0 == note);
        let times = |r: &Registers| r.rival.map(|m| m.hz / midi_hz(f32::from(note)));
        json!({
            "note": note,
            "needs": foresight::needed_growth(note),
            "growth": of().map(|f| f.2.own.map(|m| m.growth)).collect::<Vec<_>>(),
            "rival": of().map(|f| f.2.rival.map(|m| m.growth)).collect::<Vec<_>>(),
            "rivalTimesNote": of().map(|f| times(&f.2)).collect::<Vec<_>>(),
        })
    });
    Some(json!({
        "breaths": foresight::BREATHS,
        "silentPercent": share(&|_, r| growth(r.own) <= 0.0),
        "tooSlowPercent": share(&|n, r| growth(r.own) < foresight::needed_growth(n)),
        "rivalLeadsPercent": share(&|_, r| growth(r.rival) > growth(r.own).max(0.0)),
        "slurDipsSolvable": foresight::slurs_are_known(p),
        "notes": rows.collect::<Vec<_>>(),
    }))
}

/// Does the sound stay on the note asked for? Plays held notes, swells, slurs and repeated notes
/// on every `step`th note of its range and lists what failed. Needs no recording.
pub fn stability(model: &Model, ref_note: u8, step: u8) -> Value {
    const LISTED: usize = 40;
    let (low, high) = range(model, ref_note);
    let s = scan_stability(
        || {
            let mut rig = Rig::new(48_000.0);
            rig.override_model(model.clone());
            rig
        },
        low,
        high,
        step,
    );
    let kinds: Map<String, Value> =
        s.tallies().iter().map(|(what, t)| (what.to_string(), json!({ "failed": t.failed, "of": t.tried }))).collect();
    let notes: Vec<Value> = s
        .held
        .iter()
        .filter(|h| !h.faults().is_empty())
        .take(LISTED)
        .map(|h| {
            json!({
                "note": h.note, "breath": h.breath, "faults": h.faults(), "speaksMs": h.speaks_ms,
                "cents": h.cents, "warbleCents": h.warble_cents, "levelDb": h.level_db, "wobbleDb": h.wobble_db,
            })
        })
        .collect();
    let slurs: Vec<Value> =
        s.missed_slurs.iter().take(LISTED).map(|m| json!({ "from": m.from, "to": m.to, "breath": m.breath })).collect();
    let start = |m: &Start| json!({ "note": m.note, "breath": m.breath, "riseMs": m.rise_ms, "after": m.after, "speaksMs": m.speaks_ms });
    let starts: Vec<Value> = s.missed_starts.iter().take(LISTED).map(start).collect();
    // A median of nothing is NaN, which JSON shows as null.
    let dip = |from: i32, to: i32| median(s.dips.iter().filter(|d| (from..=to).contains(&d.0.abs())).map(|d| d.1));
    json!({
        "failingPercent": s.score(),
        "strainPercent": s.strain(),
        "attackSurgeDb": median(s.held.iter().filter(|h| !h.silent()).map(|h| h.surge_db)),
        "slurDipDb": { "steps": dip(1, 2), "leaps": dip(3, 11), "octaves": dip(12, 24) },
        "range": [low, high],
        "kinds": kinds,
        "notes": notes,
        "slurs": slurs,
        "starts": starts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_is_held_against_its_instrument() {
        let library = Library::factory();
        let like = |id: &str| followed(&library, library.find(id).unwrap().1).map(|s| s.id.as_str());
        assert_eq!(like("waveguide:oboe"), Some("oboe"));
        assert_eq!(like("waveguide:oboe-refit"), Some("oboe"));
        assert_eq!(like("oboe"), None);
    }
}
