//! `score` and `fit`: one card says how good a sound is, and the search follows the same card.
//! Where a sweep tries the values it is given, `fit` finds them.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Mutex;

use digiwinds_app::document::{self, SoundDocument};
use digiwinds_app::measure::table;
use digiwinds_core::analysis::card::{candidate, judge, range, Card, Plan, Reference, LINES, TONE_HZ, TOP_HZ};
use digiwinds_core::analysis::foresight::shortfall;
use digiwinds_core::analysis::read_recordings;
use digiwinds_core::analysis::search::minimize;
use digiwinds_core::analysis::wgfit::{is_settled, settle, voice, Care};
use digiwinds_core::instrument::Formant;
use digiwinds_core::render::Model;
use serde_json::{json, Value};

const MAX_EVALUATIONS: usize = 20_000;
/// A search is wide and quick first, then narrow and thorough: notes whose tone is compared, notes
/// played in every way, first step, and share of the evaluations.
const STAGES: [(usize, usize, f32, f32); 3] = [(6, 4, 0.15, 0.5), (9, 7, 0.07, 0.3), (12, 10, 0.03, 0.2)];

/// What sounds are held against.
pub struct Goal {
    reference: Reference,
    range: (u8, u8),
}

impl Goal {
    /// On the range of `model`. `like`: a sound of known instrument whose answer to breath feels right.
    pub fn new(model: &Model, ref_note: u8, files: &[String], like: Option<(&str, &Model)>) -> Result<Self, String> {
        let mut recorded = Vec::new();
        for read in read_recordings(files, TOP_HZ) {
            recorded.extend(read?);
        }
        if recorded.is_empty() && !files.is_empty() {
            return Err("no note was found in the recordings".into());
        }
        let range = range(model, ref_note);
        let reference = Reference::new(&recorded, like, range);
        if reference.targets.is_empty() && !files.is_empty() {
            return Err(format!("no recorded note lies in the range of the sound, {} to {}", range.0, range.1));
        }
        Ok(Self { reference, range })
    }

    /// `line=factor`: lets a line of the card count for more, or for less.
    pub fn weigh(&mut self, text: &str) -> Result<(), String> {
        let (line, factor) = text.split_once('=').ok_or_else(|| format!("{text}: expected line=factor"))?;
        let factor = factor.parse::<f32>().ok().filter(|f| (0.0..=100.0).contains(f));
        let factor = factor.ok_or_else(|| format!("{text}: the factor is 0 to 100"))?;
        if !LINES.contains(&line) {
            return Err(format!("the card has no line {line}; there are {}", LINES.join(", ")));
        }
        self.reference.weights.push((line.into(), factor));
        Ok(())
    }

    fn judge(&self, model: &Model, step: u8) -> Card {
        judge(model, &self.reference, &Plan::full(&self.reference, self.range, step), self.range)
    }

    /// The model with everything worked out that needs no search.
    fn settled(&self, model: &Model, notes: &[u8], care: Care) -> Model {
        match model {
            Model::Waveguide(p) => Model::Waveguide(Box::new(settle(p, &self.reference, notes, TONE_HZ, care))),
            other => other.clone(),
        }
    }

    /// Is this parameter worked out for every candidate?
    fn settles(&self, model: &Model, key: &str) -> bool {
        matches!(model, Model::Waveguide(p) if is_settled(key, p, &self.reference))
    }

    fn settled_fully(&self, model: &Model) -> Model {
        let mut notes: BTreeSet<u8> = Plan::full(&self.reference, self.range, 3).tones.into_iter().collect();
        notes.extend((self.range.0..=self.range.1).step_by(3));
        self.settled(model, &notes.into_iter().collect::<Vec<u8>>(), Care::Full)
    }
}

/// The cards of several sounds, or of variants of one, side by side.
pub fn score(goal: &Goal, sounds: &[(String, Model)], step: u8, settled: bool) -> Value {
    let judged: Vec<(String, Card)> = sounds
        .iter()
        .map(|(name, model)| {
            let model = if settled { goal.settled_fully(model) } else { model.clone() };
            (name.clone(), goal.judge(&model, step))
        })
        .collect();
    let mut report = table(&judged, &goal.reference.weights);
    report["range"] = json!([goal.range.0, goal.range.1]);
    report["recordedNotes"] = json!(goal.reference.targets.len());
    report
}

struct Range {
    key: String,
    min: f32,
    max: f32,
    log: bool,
}

impl Range {
    fn value(&self, u: f32) -> f32 {
        if self.log {
            self.min * (self.max / self.min).powf(u)
        } else {
            self.min + (self.max - self.min) * u
        }
    }

    fn unit(&self, x: f32) -> f32 {
        let u = if self.log {
            (x.max(self.min) / self.min).ln() / (self.max / self.min).ln()
        } else {
            (x - self.min) / (self.max - self.min)
        };
        u.clamp(0.0, 1.0)
    }
}

/// `key` or `key=low..high`: the parameter's range, and where the sound has it now.
fn parameter(model: &Model, text: &str, goal: &Goal) -> Result<(Range, f32), String> {
    let (key, limits) = text.split_once('=').map_or((text, None), |(k, l)| (k, Some(l)));
    let known = document::parameters(model).into_iter().find(|p| p.key == key);
    let known = known.ok_or_else(|| format!("the sound has no parameter {key}"))?;
    if goal.settles(model, key) {
        return Err(format!("{key} is worked out for every candidate; there is nothing to search"));
    }
    let (mut min, mut max, mut log) = (known.min, known.max, known.log);
    if let Model::Waveguide(p) = model {
        if let Some(field) = voice(p).iter().find(|f| f.0 == key) {
            (min, max, log) = (field.1, field.2, field.3);
        }
    }
    if let Some(limits) = limits {
        let parsed = limits.split_once("..").and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)));
        let (a, b): (f32, f32) = parsed.ok_or_else(|| format!("{text}: expected key=low..high"))?;
        if !(known.min <= a && a < b && b <= known.max) {
            return Err(format!("{key} lies between {} and {}", known.min, known.max));
        }
        (min, max) = (a, b);
    }
    let range = Range { key: key.into(), min, max, log: log && min > 0.0 };
    let start = range.unit(known.value);
    Ok((range, start))
}

/// Fits parameters of `doc` to the goal: the named ones, or for a waveguide all that decide how it
/// speaks and sounds. Returns the fitted sound, if it is better than the given one, and a report.
pub fn fit(
    doc: &SoundDocument,
    vary: &[&str],
    goal: &Goal,
    evaluations: usize,
) -> Result<(Option<SoundDocument>, Value), String> {
    if !(1..=MAX_EVALUATIONS).contains(&evaluations) {
        return Err(format!("--evaluations is 1 to {MAX_EVALUATIONS}"));
    }
    let fields = match &doc.model {
        Model::Waveguide(p) if vary.is_empty() => voice(p),
        _ if vary.is_empty() => return Err("name the parameters to fit with --vary key[=low..high]".into()),
        _ => Vec::new(),
    };
    let searched = fields.iter().map(|f| f.0).filter(|key| !goal.settles(&doc.model, key));
    let names = searched.chain(vary.iter().copied());
    let found = names.map(|name| parameter(&doc.model, name, goal)).collect::<Result<Vec<_>, _>>()?;
    let (ranges, mut best): (Vec<Range>, Vec<f32>) = found.into_iter().unzip();
    let sound = |from: &Model, u: &[f32]| -> Result<Model, String> {
        let mut out = from.clone();
        for (r, &u) in ranges.iter().zip(u) {
            document::set_parameter(&mut out, &r.key, r.value(u)).map_err(|e| e.to_string())?;
        }
        Ok(out)
    };
    // Candidates settle from the best sound so far: its output path is nearly theirs.
    let mut from = goal.settled_fully(&doc.model);
    let mut used = 0;
    for (stage, (tones, played, step, share)) in STAGES.into_iter().enumerate() {
        let plan = Plan::new(&goal.reference, goal.range, tones, played);
        let care = if stage == 0 { Care::Quick } else { Care::Fair };
        let base = Mutex::new(from.clone());
        let heard: Mutex<Vec<(Vec<f32>, Model)>> = Mutex::default();
        let cost = |u: &[f32], bound: f32| {
            let start = base.lock().expect("base").clone();
            let Ok(model) = sound(&start, u) else { return 1e6 };
            let model = goal.settled(&model, &plan.tones, care);
            let cost = candidate(&model, &goal.reference, &plan, goal.range, bound).cost(&goal.reference.weights);
            heard.lock().expect("heard").push((u.to_vec(), model));
            if cost.is_finite() {
                cost
            } else {
                1e6
            }
        };
        let share = ((evaluations as f32 * share) as usize).max(1);
        // Notes that cannot speak in time are known before they are played.
        let glance = |u: &[f32]| {
            let start = base.lock().expect("base").clone();
            match sound(&start, u) {
                Ok(Model::Waveguide(p)) => shortfall(&p, &plan.played).unwrap_or(0.0),
                _ => 0.0,
            }
        };
        (best, _) = minimize(&cost, Some(&glance), &best, step, share, |tried, cost, x| {
            eprint!(
                "\rstage {} of {}: {} of {evaluations} tried, cost {cost:.2} ",
                stage + 1,
                STAGES.len(),
                used + tried
            );
            let mut heard = heard.lock().expect("heard");
            if let Some((_, model)) = heard.iter().find(|(u, _)| u == x) {
                *base.lock().expect("base") = model.clone();
            }
            heard.clear();
        });
        used += share;
        from = base.into_inner().expect("base");
    }
    eprintln!();
    let fitted = goal.settled_fully(&sound(&from, &best)?);
    let cards = [("before".to_string(), goal.judge(&doc.model, 2)), ("after".to_string(), goal.judge(&fitted, 2))];
    let mut report = table(&cards, &goal.reference.weights);
    let improved = cards[1].1.cost(&goal.reference.weights) < cards[0].1.cost(&goal.reference.weights);
    report["improved"] = json!(improved);
    report["recordedNotes"] = json!(goal.reference.targets.len());
    let out = SoundDocument { model: fitted, ..doc.clone() };
    report["changed"] = json!(changes(&doc.model, &out.model));
    Ok((improved.then_some(out), report))
}

/// The parameters in which two sounds of one engine differ.
pub fn changes(a: &Model, b: &Model) -> Vec<Value> {
    let (a, b) = (document::parameters(a), document::parameters(b));
    let pairs = a.iter().zip(&b).filter(|(a, b)| a.key == b.key && a.value != b.value);
    pairs.map(|(a, b)| json!({ "key": a.key, "from": a.value, "to": b.value })).collect()
}

/// The changes as lines for a factory profile, so that a fitted sound can be taken over as it is.
/// Tables are given whole.
pub fn source(a: &Model, b: &Model) -> Vec<String> {
    let changed = changes(a, b);
    let keys: Vec<&str> = changed.iter().filter_map(|c| c["key"].as_str()).collect();
    let Model::Waveguide(p) = b else {
        return changed.iter().map(|c| format!("{}: {:?},", c["key"].as_str().unwrap_or(""), c["to"])).collect();
    };
    let mut out: Vec<String> =
        keys.iter().filter_map(|key| Some(format!("{key}: {:?},", rounded(p.field(key)?)))).collect();
    let any = |start: &str| keys.iter().any(|k| k.starts_with(start));
    let table = |name: &str, t: &[f32]| format!("{name}: {:?},", t.iter().map(|x| rounded(*x)).collect::<Vec<_>>());
    if any("body") {
        let formant = |f: &Formant| {
            let [hz, db, octaves] = [f.hz, f.db, f.octaves].map(rounded);
            format!("Formant {{ hz: {hz:?}, db: {db:?}, octaves: {octaves:?} }}")
        };
        out.push(format!("body: [{}],", p.body.iter().map(formant).collect::<Vec<_>>().join(", ")));
    }
    out.extend(any("tune_").then(|| table("tune", &p.tune)));
    out.extend(any("trim_").then(|| table("trim", &p.trim)));
    out
}

/// To four digits: more is noise.
fn rounded(x: f32) -> f32 {
    format!("{x:.3e}").parse().unwrap_or(x)
}

/// The recordings named on the command line; a folder stands for the files in it.
pub fn files<'a>(words: impl Iterator<Item = &'a str>) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for word in words {
        if Path::new(word).is_dir() {
            let entries = std::fs::read_dir(word).map_err(|e| format!("{word}: {e}"))?;
            out.extend(entries.flatten().map(|e| e.path()).filter(|p| p.is_file()).map(|p| p.display().to_string()));
        } else {
            out.push(word.to_string());
        }
    }
    out.sort();
    Ok(out)
}
