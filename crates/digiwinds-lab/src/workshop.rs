//! Parameter sweeps as self-contained jobs. A job folder holds the resolved sound, copies of its
//! phrases and every result, so a trial can be rendered again later. Nothing here touches a
//! playing sound: a winner becomes a sound only through `promote`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use digiwinds_app::compare;
use digiwinds_app::document::{self, SoundDocument};
use digiwinds_app::library::{Library, Origin};
use digiwinds_app::measure::{level_span, mean, measure, MAX_HZ};
use digiwinds_app::offline::{self, Options, Rendering};
use digiwinds_app::playing::wait_for_quiet;
use digiwinds_app::take::Take;
use digiwinds_core::analysis::audio::read_audio;
use digiwinds_core::analysis::note::{analyze_notes, Note};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

const MAX_TRIALS: usize = 256;
const MAX_PHRASES: usize = 16;
const MAX_PHRASE_SECONDS: f64 = 60.0;
const MAX_OUTPUT_BYTES: u64 = 2 << 30;
/// Measures a candidate is ranked by; each stays a separate axis. Differences smaller than the
/// step are none: else nearly every trial would be the best at something.
const RANKED: [(&str, f64); 3] = [("harmonicDistanceDb", 0.1), ("pitchErrorCents", 1.0), ("attackDifferenceMs", 5.0)];

type Result<T> = std::result::Result<T, String>;

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn read(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Replaces the file in one step, so a reader never sees half of it.
fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, bytes)
        .and_then(|()| std::fs::rename(&temp, path))
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn write_json(path: &Path, value: &Value) -> Result<()> {
    write(path, format!("{value:#}\n").as_bytes())
}

fn read_json(path: &Path) -> Result<Value> {
    serde_json::from_slice(&read(path)?).map_err(|e| format!("{}: {e}", path.display()))
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

/// Every combination of the varied values; the first trial is the unchanged base.
fn expand(vary: &Value) -> Result<Vec<Map<String, Value>>> {
    let vary = vary.as_object().filter(|v| !v.is_empty()).ok_or("\"vary\" names no parameter")?;
    let mut trials = vec![Map::new()];
    for (key, values) in vary {
        let values = values.as_array().filter(|v| !v.is_empty() && v.iter().all(Value::is_number));
        let values = values.ok_or(format!("vary.{key}: expected a list of numbers"))?;
        if trials.len().saturating_mul(values.len()) >= MAX_TRIALS {
            return Err(format!("more than {MAX_TRIALS} trials"));
        }
        trials = trials
            .iter()
            .flat_map(|trial| {
                values.iter().map(move |value| {
                    let mut next = trial.clone();
                    next.insert(key.clone(), value.clone());
                    next
                })
            })
            .collect();
    }
    trials.insert(0, Map::new());
    Ok(trials)
}

/// The base sound with a trial's values.
fn trial_sound(manifest: &Value, set: &Value) -> Result<SoundDocument> {
    let mut doc = document::parse(&manifest["base"].to_string()).map_err(|e| format!("base: {e}"))?;
    for (key, value) in set.as_object().into_iter().flatten() {
        let value = value.as_f64().ok_or(format!("{key}: not a number"))? as f32;
        document::set_parameter(&mut doc.model, key, value).map_err(|e| e.to_string())?;
        if key == "ref_note" {
            doc.ref_note = value as u8;
        }
    }
    Ok(doc)
}

struct Phrase {
    name: String,
    split: &'static str,
    take: Take,
    reference: Option<Vec<Note>>,
}

fn load_phrases(job: &Path, manifest: &Value) -> Result<Vec<Phrase>> {
    let mut phrases = Vec::new();
    for (split, key) in [("train", "train"), ("held", "heldOut")] {
        for (index, entry) in list(manifest, key).iter().enumerate() {
            let input = |field: &str| -> Result<Option<Vec<u8>>> {
                let Some(name) = entry[field].as_str() else { return Ok(None) };
                let bytes = read(&job.join("inputs").join(name))?;
                if !name.starts_with(&sha256(&bytes)) {
                    return Err(format!("inputs/{name} has changed since the job was made"));
                }
                Ok(Some(bytes))
            };
            let bytes = input("take")?.ok_or(format!("{key}[{index}]: no take"))?;
            let take = Take::read(&bytes[..]).map_err(|e| format!("{key}[{index}]: {e}"))?;
            let reference = input("reference")?
                .map(|bytes| read_audio(&bytes).map(|a| analyze_notes(&a.samples, a.sample_rate, MAX_HZ)))
                .transpose()
                .map_err(|e| format!("{key}[{index}] reference: {e}"))?;
            phrases.push(Phrase { name: format!("{split}-{index}"), split, take, reference });
        }
    }
    Ok(phrases)
}

fn render(manifest: &Value, doc: &SoundDocument, take: &Take) -> Result<Rendering> {
    let options = Options {
        sample_rate: manifest["rate"].as_u64().unwrap_or(48_000) as u32,
        sound: Some(doc.clone().into_sound(Origin::File(PathBuf::from("trial.json")))),
        ..Options::default()
    };
    offline::render(take, &Library::factory(), &options)
}

fn audio_hash(r: &Rendering) -> String {
    sha256(&compare::wav_bytes(r.sample_rate, &r.left, &r.right))
}

fn mono(r: &Rendering) -> Vec<f32> {
    r.left.iter().zip(&r.right).map(|(l, r)| 0.5 * (l + r)).collect()
}

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32).sqrt()
}

/// Renders one trial over every phrase. `None` if the job was cancelled meanwhile.
fn run_trial(job: &Path, manifest: &Value, phrases: &[Phrase], index: usize) -> Result<Option<Value>> {
    let set = &manifest["trials"][index]["set"];
    let doc = trial_sound(manifest, set)?;
    let dir = job.join("trials").join(format!("{index:03}"));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut results = Vec::new();
    let (started, mut seconds) = (Instant::now(), 0.0);
    for phrase in phrases {
        if job.join("cancel").exists() {
            return Ok(None);
        }
        let rendering = render(manifest, &doc, &phrase.take)?;
        let samples = mono(&rendering);
        let rate = rendering.sample_rate as f32;
        seconds += samples.len() as f32 / rate;
        let notes = analyze_notes(&samples, rate, MAX_HZ);
        let mut problems = Vec::new();
        if rendering.peak() < 1e-4 {
            problems.push("silent".to_string());
        }
        if rendering.faults > 0 {
            problems.push(format!("non-finite values in {} ticks", rendering.faults));
        }
        let measures = phrase.reference.as_deref().and_then(|r| {
            let measures = measure(&notes, r);
            if measures.is_none() {
                problems.push(format!("{} notes against {} in the reference", notes.len(), r.len()));
            }
            measures
        });
        compare::write(&dir.join(format!("{}.wav", phrase.name)), &rendering).map_err(|e| e.to_string())?;
        results.push(json!({
            "name": phrase.name,
            "split": phrase.split,
            "audioSha256": audio_hash(&rendering),
            "peak": rendering.peak(),
            "rmsDb": 20.0 * rms(&samples).max(1e-10).log10(),
            "levelSpanDb": (!notes.is_empty()).then(|| level_span(&notes)),
            "notes": notes.len(),
            "measures": measures,
            "problems": problems,
        }));
    }
    let result = json!({
        "trial": index,
        "set": set,
        "hash": doc.hash(),
        "train": summary(&results, "train"),
        "heldOut": summary(&results, "held"),
        "phrases": results,
        // Not reproducible; a rough guide to the cost of the sound.
        "renderSecondsPerSecond": started.elapsed().as_secs_f32() / seconds.max(1e-3),
    });
    write_json(&dir.join("result.json"), &result)?;
    Ok(Some(result))
}

/// The mean of each measure over a split, only if every phrase in it gave one.
fn summary(phrases: &[Value], split: &str) -> Value {
    let of: Vec<&Value> = phrases.iter().filter(|p| p["split"] == split).collect();
    if of.is_empty() || of.iter().any(|p| !p["measures"].is_object() || !list(p, "problems").is_empty()) {
        return Value::Null;
    }
    let keys = of[0]["measures"].as_object().into_iter().flat_map(Map::keys);
    keys.map(|key| {
        let value = mean(of.iter().filter_map(|p| p["measures"][key].as_f64()).map(|v| v as f32));
        (key.clone(), json!(value))
    })
    .collect::<Map<_, _>>()
    .into()
}

/// Trials no other trial beats on every training measure.
fn candidates(trials: &[Value]) -> Vec<Value> {
    let score = |t: &Value| RANKED.map(|(m, step)| t["train"][m].as_f64().map(|v| (v / step).round()));
    let beats = |a: &Value, b: &Value| {
        let pairs = || score(a).into_iter().zip(score(b));
        pairs().all(|(a, b)| a <= b) && pairs().any(|(a, b)| a < b)
    };
    let ranked: Vec<&Value> = trials.iter().filter(|t| t["train"].is_object()).collect();
    ranked
        .iter()
        .filter(|t| !ranked.iter().any(|other| beats(other, t)))
        .map(|t| json!({ "trial": t["trial"], "set": t["set"], "train": t["train"], "heldOut": t["heldOut"] }))
        .collect()
}

/// Makes the job folder from a spec file: resolves the base and copies the phrases in.
fn prepare(spec_path: &Path, library: &Library, job: &Path) -> Result<Value> {
    let spec = read_json(spec_path)?;
    let known = ["version", "base", "vary", "train", "heldOut", "rate"];
    let object = spec.as_object().ok_or("the spec is not an object")?;
    if let Some(key) = object.keys().find(|k| !known.contains(&k.as_str())) {
        return Err(format!("unknown field {key}"));
    }
    if spec["version"] != 1 {
        return Err("\"version\": 1 is required".into());
    }
    let folder = spec_path.parent().unwrap_or(Path::new("."));
    let name = spec["base"].as_str().ok_or("\"base\" names a sound or a document")?;
    let sound = if name.ends_with(".json") {
        let path = folder.join(name);
        document::load(&path).map_err(|e| e.to_string())?.into_sound(Origin::File(path))
    } else {
        library.find(name).ok_or(format!("no sound called {name}"))?.1.clone()
    };
    let base = SoundDocument::copy_of(&sound, "user:trial", &sound.name).map_err(|e| e.to_string())?;
    let rate = match &spec["rate"] {
        Value::Null => 48_000,
        rate => rate.as_u64().filter(|r| (8_000..=192_000).contains(r)).ok_or("rate must be 8000 to 192000")?,
    };

    let trials = expand(&spec["vary"])?;
    let mut manifest = json!({
        "version": 1,
        "program": env!("CARGO_PKG_VERSION"),
        "timing": "next-tick-16",
        "rate": rate,
        "base": base.to_value(),
        "trials": trials.iter().map(|set| json!({ "set": set })).collect::<Vec<_>>(),
    });
    // Refuse impossible values before anything is written.
    for trial in &trials {
        let doc = trial_sound(&manifest, &Value::Object(trial.clone()))?;
        document::exercise(&doc.model, rate as f32).map_err(|e| format!("{}: {e}", Value::Object(trial.clone())))?;
    }
    if list(&spec, "train").is_empty() {
        return Err("\"train\" lists no phrase".into());
    }
    if list(&spec, "train").len() + list(&spec, "heldOut").len() > MAX_PHRASES {
        return Err(format!("more than {MAX_PHRASES} phrases"));
    }

    let mut inputs: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut seconds = 0.0;
    for key in ["train", "heldOut"] {
        let mut entries = Vec::new();
        for entry in list(&spec, key) {
            let mut copy = |field: &str, extension: &str| -> Result<Option<String>> {
                let Some(file) = entry[field].as_str() else { return Ok(None) };
                let bytes = read(&folder.join(file))?;
                let name = format!("{}.{extension}", sha256(&bytes));
                inputs.insert(name.clone(), bytes);
                Ok(Some(name))
            };
            let take = copy("take", "jsonl")?.ok_or(format!("{key}: every phrase needs a \"take\""))?;
            let reference = copy("reference", "wav")?;
            let parsed = Take::read(&inputs[&take][..]).map_err(|e| format!("{key}: {e}"))?;
            let length = render(&manifest, &base, &parsed)?.left.len() as f64 / rate as f64;
            if length > MAX_PHRASE_SECONDS {
                return Err(format!("{key}: a phrase of {length:.0} s is longer than {MAX_PHRASE_SECONDS} s"));
            }
            seconds += length;
            entries.push(json!({ "take": take, "reference": reference }));
        }
        manifest[key] = entries.into();
    }
    let bytes = (seconds * rate as f64 * 8.0) as u64 * trials.len() as u64;
    if bytes > MAX_OUTPUT_BYTES {
        return Err(format!("the renders would take {} MiB; the limit is {}", bytes >> 20, MAX_OUTPUT_BYTES >> 20));
    }

    if job.read_dir().is_ok_and(|mut d| d.next().is_some()) {
        return Err(format!("{} is not empty", job.display()));
    }
    let store = job.join("inputs");
    std::fs::create_dir_all(&store).map_err(|e| format!("{}: {e}", store.display()))?;
    for (name, bytes) in inputs {
        write(&store.join(name), &bytes)?;
    }
    write_json(&job.join("manifest.json"), &manifest)?;
    Ok(manifest)
}

/// Runs a sweep with at most `workers` renders at a time, until done or cancelled.
/// `yields`: it pauses while someone plays on this machine.
pub fn sweep(spec: &Path, library: &Library, job: &Path, workers: usize, yields: bool) -> Result<Value> {
    let manifest = prepare(spec, library, job)?;
    let phrases = load_phrases(job, &manifest)?;
    let count = list(&manifest, "trials").len();
    let limit = std::thread::available_parallelism().map_or(1, |n| n.get());
    let next = AtomicUsize::new(0);
    let done: Mutex<BTreeMap<usize, Value>> = Mutex::default();
    let failure: Mutex<Option<String>> = Mutex::default();
    std::thread::scope(|scope| {
        for _ in 0..workers.clamp(1, limit).min(count) {
            scope.spawn(|| loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                if index >= count || failure.lock().is_ok_and(|f| f.is_some()) {
                    break;
                }
                if yields {
                    wait_for_quiet(|| job.join("cancel").exists());
                }
                match run_trial(job, &manifest, &phrases, index) {
                    Ok(Some(result)) => {
                        if let Ok(mut done) = done.lock() {
                            done.insert(index, result);
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        if let Ok(mut failure) = failure.lock() {
                            failure.get_or_insert(format!("trial {index}: {e}"));
                        }
                    }
                }
            });
        }
    });
    let trials: Vec<Value> = done.into_inner().map_err(|e| e.to_string())?.into_values().collect();
    let failure = failure.into_inner().map_err(|e| e.to_string())?;
    let status = match &failure {
        Some(_) => "failed",
        None if trials.len() < count => "cancelled",
        None => "complete",
    };
    let ranked = candidates(&trials);
    let mut warnings = Vec::new();
    if ranked.is_empty() {
        warnings.push("no trial has comparable training measures (a reference per phrase is needed): listen instead");
    }
    if list(&manifest, "heldOut").is_empty() {
        warnings.push("no held-out phrase: a candidate may only suit the training phrases");
    }
    let results = json!({
        "status": status,
        "error": failure,
        "completed": trials.len(),
        "of": count,
        "candidates": ranked,
        "warnings": warnings,
        "trials": trials,
    });
    write_json(&job.join("results.json"), &results)?;
    Ok(results)
}

pub fn cancel(job: &Path) -> Result<Value> {
    read(&job.join("manifest.json"))?;
    write(&job.join("cancel"), b"")?;
    Ok(json!({ "cancelling": job }))
}

fn trial_index(manifest: &Value, trial: &str) -> Result<usize> {
    let count = list(manifest, "trials").len();
    trial.parse().ok().filter(|&i| i < count).ok_or(format!("no trial {trial}; there are {count}"))
}

/// Renders a trial again from the job folder and compares it with what the sweep heard.
pub fn reproduce(job: &Path, trial: &str) -> Result<Value> {
    let manifest = read_json(&job.join("manifest.json"))?;
    let index = trial_index(&manifest, trial)?;
    let recorded = read_json(&job.join("trials").join(format!("{index:03}")).join("result.json"))?;
    let doc = trial_sound(&manifest, &manifest["trials"][index]["set"])?;
    let mut phrases = Vec::new();
    for phrase in load_phrases(job, &manifest)? {
        let hash = audio_hash(&render(&manifest, &doc, &phrase.take)?);
        let then = list(&recorded, "phrases").iter().find(|p| p["name"] == phrase.name.as_str());
        let identical = then.is_some_and(|p| p["audioSha256"] == hash.as_str());
        phrases.push(json!({ "name": phrase.name, "identical": identical }));
    }
    let identical = phrases.iter().all(|p| p["identical"] == true);
    let program = env!("CARGO_PKG_VERSION");
    Ok(json!({
        "trial": index,
        "identical": identical,
        "phrases": phrases,
        "programThen": manifest["program"],
        "programNow": program,
    }))
}

/// The sound of a trial, for saving under its own name.
pub fn promoted(job: &Path, trial: &str, id: &str, name: Option<&str>) -> Result<SoundDocument> {
    let manifest = read_json(&job.join("manifest.json"))?;
    let index = trial_index(&manifest, trial)?;
    let mut doc = trial_sound(&manifest, &manifest["trials"][index]["set"])?;
    doc.id = id.into();
    if let Some(name) = name {
        doc.name = name.into();
    }
    Ok(doc)
}

/// Copies of one phrase from several trials, equally loud and in an order the listener cannot
/// know. Levels are only lowered, so nothing clips.
pub fn blind(job: &Path, trials: &[String], phrase: &str, seed: u64) -> Result<Value> {
    let manifest = read_json(&job.join("manifest.json"))?;
    if !(2..=26).contains(&trials.len()) {
        return Err("name 2 to 26 trials".into());
    }
    let mut renders = Vec::new();
    for trial in trials {
        let index = trial_index(&manifest, trial)?;
        let path = job.join("trials").join(format!("{index:03}")).join(format!("{phrase}.wav"));
        let recorded = compare::read(&path)?;
        let level = rms(&recorded.left);
        if level < 1e-5 {
            return Err(format!("trial {index} is silent"));
        }
        renders.push((index, level, recorded));
    }
    let quietest = renders.iter().map(|r| r.1).fold(f32::MAX, f32::min);
    renders.sort_by_key(|r| sha256(format!("{seed} {}", r.0).as_bytes()));
    let dir = job.join("blind");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut key = Map::new();
    let mut files = Vec::new();
    for ((index, level, recorded), letter) in renders.into_iter().zip('A'..='Z') {
        let gain = quietest / level;
        let scale = |channel: &[f32]| channel.iter().map(|s| s * gain).collect::<Vec<_>>();
        let file = dir.join(format!("{letter}.wav"));
        write(&file, &compare::wav_bytes(recorded.sample_rate, &scale(&recorded.left), &scale(&recorded.right)))?;
        files.push(file);
        key.insert(letter.to_string(), json!(index));
    }
    write_json(&dir.join("key.json"), &Value::Object(key))?;
    Ok(json!({ "files": files, "key": dir.join("key.json"), "phrase": phrase }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trials_are_the_base_and_every_combination() {
        let trials = expand(&json!({ "a": [1, 2], "b": [3, 4, 5] })).unwrap();
        assert_eq!(trials.len(), 7);
        assert!(trials[0].is_empty());
        assert!(expand(&json!({})).is_err());
        assert!(expand(&json!({ "a": vec![1; 300] })).is_err());
    }

    #[test]
    fn candidates_are_those_nothing_beats_on_every_measure() {
        let trial = |n: u64, h: f64, p: f64, a: f64| {
            let train = json!({ "harmonicDistanceDb": h, "pitchErrorCents": p, "attackDifferenceMs": a });
            json!({ "trial": n, "train": train })
        };
        // The last one is a hair better at pitch than trial 1, and worse in harmonics.
        let trials = [
            trial(0, 3.0, 3.0, 13.0),
            trial(1, 1.0, 2.0, 2.0),
            trial(2, 2.0, 1.0, 2.0),
            trial(3, 1.5, 1.9, 2.0),
            json!({}),
        ];
        let kept: Vec<_> = candidates(&trials).iter().map(|c| c["trial"].as_u64().unwrap()).collect();
        assert_eq!(kept, [1, 2]);
    }

    #[test]
    fn unrelated_notes_are_not_measured() {
        assert_eq!(measure(&[], &[]), None);
    }

    #[test]
    fn a_cancelled_job_renders_nothing_more() {
        let dir = std::env::temp_dir().join(format!("dw-lab-cancel-{}", std::process::id()));
        let job = dir.join("job");
        std::fs::create_dir_all(&dir).unwrap();
        let phrase = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/fixtures/phrase.jsonl");
        std::fs::copy(phrase, dir.join("phrase.jsonl")).unwrap();
        let spec = json!({
            "version": 1, "base": "clarinet", "vary": { "soft_brightness": [0.5] },
            "train": [{ "take": "phrase.jsonl" }],
        });
        std::fs::write(dir.join("spec.json"), spec.to_string()).unwrap();
        let manifest = prepare(&dir.join("spec.json"), &Library::factory(), &job).unwrap();
        let phrases = load_phrases(&job, &manifest).unwrap();
        cancel(&job).unwrap();
        assert_eq!(run_trial(&job, &manifest, &phrases, 0), Ok(None));
        assert!(!job.join("trials/000/result.json").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
