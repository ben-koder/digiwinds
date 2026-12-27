//! `dw-lab`: offline jobs on sounds and takes. Every command prints one JSON value; a failure
//! prints `{"error": …}` and exits with status 1. Nothing here opens a device or a live session.

mod demo;
mod fit;
mod load;
mod workshop;

use std::io::BufReader;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use digiwinds_app::compare;
use digiwinds_app::document::{self, SoundDocument};
use digiwinds_app::library::{Library, Sound};
use digiwinds_app::measure::{self, followed};
use digiwinds_app::offline::{self, Options, Replay};
use digiwinds_app::params::{
    ParamDesc, EXT_PARAMS, HYBRID_PARAMS, LAYER_PARAMS, ROUTE_PARAMS, SPECTRAL_PARAMS, SYNTH_PARAMS, WAVEGUIDE_PARAMS,
};
use digiwinds_app::take::Take;
use digiwinds_core::analysis::note::analyze_notes;
use digiwinds_core::render::Model;
use digiwinds_core::synth::{ControllerProfile, FxMode, FxParams};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const USAGE: &str = "usage: dw-lab <command>
  models                                list the sound models
  params [--model waveguide|hybrid|synth|ewi]  a model's parameters (default: spectral)
  sounds                                list the sounds
  export <sound> <file.json>            write a sound as a document  [--id user:x] [--name N]
  validate <file.json>                  check a document
  fork <sound> <file.json> --id user:x  edit a copy  [--name N] [--set key=value]...
  render <take> --out <file.wav>        render a take  [--sound <sound>] [--rate Hz]
         [--replay auto|raw|effective] [--dry] [--controller ewi4000s|ewi5000|ewiusb|aerophone|generic]
  demo <piece> --out <file.wav>         one of the pieces of the demo  [--sound <sound>]... one after
         the other  [--alone] without the band  [--rate Hz]
  compare <a.wav> <b.wav>               first divergent event, control tick and audio frame
  stability <sound> [--step N]          does it stay on its notes? held, swelling, slurred, repeated
  registers <sound> [--step N]          how fast each note of a waveguide grows, and whether another
         register grows faster: worked out, not played
  load [<sound>[+<sound>]]...           render time per audio period, and how loud two parts add up
         [--frames 64] [--rate Hz] [--seconds 4] [--paced] [--busy] [--effects]
         default: every sound, and the costliest and the loudest two together
  score <sound>...                      one card for each: tone, breath, attacks, slurs, stability
         [--recordings <file or folder>]... [--like <sound>|none] [--step N]
         [--try key=value[,key=value]...]... variants of each sound   [--settle]
  fit <sound> <file.json> --id user:x   search for a better card  [--vary key[=low..high]]...
         [--recordings <file or folder>]... [--like <sound>|none] [--evaluations N] [--name N]
  diff <sound> <sound>                  the parameters that differ, and as source of a profile
  sweep <spec.json> --out <job folder>  try parameter values on phrases [--jobs N]
  cancel <job>                          stop a running sweep
  reproduce <job> <trial>               render a trial again and compare
  blind <job> <trial>... [--phrase p]   level-matched copies in a hidden order (p: train-0, held-0)
  promote <job> <trial> <file.json> --id user:x   save a trial's sound  [--name N]
  take import <in.mid> <out.jsonl>      import a MIDI take
  take export-midi <take> <out.mid>     export a take's raw input
<sound> is a sound id or a document file. --sounds <dir> adds the documents in a folder,
--bank <file.syx> the programs of an EWI bank.
--like: whose answer to breath to follow; for a waveguide the spectral sound of its instrument.
--weigh <line>=<factor> lets a line of the card count for more (tone=3) or for nothing (click=0).
--settle: tune each variant and work out its output path and level first, as fit does.
sweep, fit and score pause while someone plays dw-sound on this machine; --no-wait: they go on.
export, fork and fit also take --origin, --credits and --license, which go into the document.
--id user:x is a sound of your own; for the sounds that come with DigiWinds it names the engine
(--id waveguide:flute-new, for a file in sounds/alternatives).
Existing files are only overwritten with --force.";

#[derive(Default)]
struct Args {
    words: Vec<String>,
    options: Vec<(String, String)>,
    flags: Vec<String>,
}

const VALUE_OPTIONS: [&str; 25] = [
    "id",
    "name",
    "origin",
    "credits",
    "license",
    "set",
    "out",
    "sound",
    "rate",
    "replay",
    "controller",
    "sounds",
    "bank",
    "model",
    "jobs",
    "phrase",
    "step",
    "vary",
    "recordings",
    "like",
    "try",
    "weigh",
    "evaluations",
    "frames",
    "seconds",
];

impl Args {
    fn parse(mut raw: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut args = Args::default();
        while let Some(word) = raw.next() {
            match word.strip_prefix("--") {
                Some(name) if VALUE_OPTIONS.contains(&name) => {
                    let value = raw.next().ok_or(format!("--{name} needs a value"))?;
                    args.options.push((name.into(), value));
                }
                Some(name)
                    if ["alone", "dry", "force", "paced", "busy", "effects", "settle", "no-wait"].contains(&name) =>
                {
                    args.flags.push(name.into())
                }
                Some(name) => return Err(format!("unknown option --{name}")),
                None => args.words.push(word),
            }
        }
        Ok(args)
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.options.iter().rev().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.options.iter().filter(move |(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    fn flag(&self, name: &str) -> bool {
        self.flags.iter().any(|f| f == name)
    }

    fn word(&self, index: usize, what: &str) -> Result<&str, String> {
        self.words.get(index).map(String::as_str).ok_or(format!("missing {what}\n{USAGE}"))
    }
}

struct Failure(Value);

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Failure(json!({ "error": message }))
    }
}

impl From<document::Error> for Failure {
    fn from(e: document::Error) -> Self {
        let issues: Vec<Value> = e.0.iter().map(|i| json!({ "path": i.path, "message": i.message })).collect();
        Failure(json!({ "error": e.to_string(), "issues": issues }))
    }
}

fn library(args: &Args) -> Result<Library, Failure> {
    let mut library = Library::factory();
    if let Some(dir) = args.get("sounds") {
        let problems = library.load_dir(Path::new(dir));
        if !problems.is_empty() {
            return Err(Failure(json!({ "error": "some sound documents did not load", "problems": problems })));
        }
    }
    if let Some(bank) = args.get("bank") {
        let bytes = std::fs::read(bank).map_err(|e| format!("{bank}: {e}"))?;
        library.add_bank(&digiwinds_core::parse_bank(&bytes).map_err(|e| format!("{bank}: {e}"))?.patches);
    }
    Ok(library)
}

/// A sound by id, or from a document file.
fn sound(library: &Library, name: &str) -> Result<Sound, Failure> {
    if name.ends_with(".json") {
        let path = PathBuf::from(name);
        return Ok(document::load(&path)?.into_sound(digiwinds_app::library::Origin::File(path)));
    }
    let found = library.find(name).ok_or(format!("no sound called {name} (see dw-lab sounds)"))?;
    Ok(found.1.clone())
}

/// The document of a sound, renamed by `--id` and `--name`.
fn document_of(args: &Args, sound: &Sound) -> Result<SoundDocument, Failure> {
    let slug: String = sound.id.trim_start_matches("user:").replace(|c: char| !c.is_ascii_alphanumeric(), "-");
    let id = args.get("id").map_or_else(|| format!("user:{}", slug.to_ascii_lowercase()), String::from);
    if !document::valid_id(&id, sound.engine()) {
        return Err(format!("{id}: {}", document::ID_FORM).into());
    }
    let name = args.get("name").unwrap_or(&sound.name);
    let mut doc = SoundDocument::copy_of(sound, &id, name)?;
    for key in ["origin", "credits", "license"] {
        if let Some(text) = args.get(key) {
            doc.about.set(key, text)?;
        }
    }
    Ok(doc)
}

/// Long measurements hold back while someone plays on this machine.
fn yield_to_players(args: &Args) {
    if !args.flag("no-wait") {
        digiwinds_core::analysis::par::GATE.set(|| digiwinds_app::playing::wait_for_quiet(|| false)).ok();
    }
}

fn refuse_overwrite(args: &Args, path: &Path) -> Result<(), Failure> {
    if path.exists() && !args.flag("force") {
        return Err(format!("{} exists; use --force to replace it", path.display()).into());
    }
    Ok(())
}

fn save_document(args: &Args, doc: &SoundDocument, path: &str) -> Result<Value, Failure> {
    let path = Path::new(path);
    refuse_overwrite(args, path)?;
    // Check the result as a reader will see it, and that it survives extreme playing.
    document::parse(&doc.to_json())?;
    document::exercise(&doc.model, 48_000.0)?;
    document::save(doc, path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(json!({ "written": path, "id": doc.id, "hash": doc.hash() }))
}

fn read_take(path: &str) -> Result<Take, Failure> {
    if path.ends_with(".mid") {
        let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        return Ok(Take::from_smf(&bytes)?);
    }
    let file = std::fs::File::open(path).map_err(|e| format!("{path}: {e}"))?;
    Ok(Take::read(BufReader::new(file)).map_err(|e| format!("{path}: {e}"))?)
}

fn controller(name: &str) -> Result<ControllerProfile, Failure> {
    Ok(match name {
        "ewi4000s" => ControllerProfile::Ewi4000s,
        "ewi5000" => ControllerProfile::Ewi5000,
        "ewiusb" => ControllerProfile::EwiUsb,
        "aerophone" => ControllerProfile::Aerophone,
        "generic" => ControllerProfile::GenericWind,
        _ => return Err(format!("unknown controller {name}").into()),
    })
}

fn render(args: &Args) -> Result<Value, Failure> {
    let input = args.word(1, "take")?;
    let out = PathBuf::from(args.get("out").ok_or("missing --out".to_string())?);
    refuse_overwrite(args, &out)?;
    let library = library(args)?;
    let take = read_take(input)?;
    let chosen = args.get("sound").map(|s| sound(&library, s)).transpose()?;
    let rate = match args.get("rate") {
        Some(r) => r.parse().map_err(|_| format!("bad rate {r}"))?,
        None if take.header.sample_rate > 0 => take.header.sample_rate,
        None => 48_000,
    };
    let replay = match args.get("replay").unwrap_or("auto") {
        "auto" => Replay::Auto,
        "raw" => Replay::Raw,
        "effective" => Replay::Effective,
        other => return Err(format!("unknown replay {other}").into()),
    };
    let options = Options {
        sample_rate: rate,
        replay,
        sound: chosen,
        controller: args.get("controller").map(|c| controller(c).map(ControllerProfile::default_config)).transpose()?,
        fx: args.flag("dry").then(|| FxParams { mode: FxMode::Dry, ..FxParams::default() }),
        ..Options::default()
    };
    let rendering = offline::render(&take, &library, &options)?;
    compare::write(&out, &rendering).map_err(|e| format!("{}: {e}", out.display()))?;

    let mut warnings = Vec::new();
    if rendering.peak() < 1e-4 {
        warnings.push("the render is silent".to_string());
    }
    if rendering.faults > 0 {
        warnings.push(format!("the model produced non-finite values in {} ticks", rendering.faults));
    }
    if take.gaps() > 0 {
        warnings.push(format!("the take has {} gaps", take.gaps()));
    }
    if !take.header.exact_start {
        warnings.push("the take did not start from a reset: the result is approximate".into());
    }
    let mono: Vec<f32> = rendering.left.iter().zip(&rendering.right).map(|(l, r)| 0.5 * (l + r)).collect();
    let notes: Vec<Value> = analyze_notes(&mono, rate as f32, 8000.0)
        .iter()
        .map(|n| {
            json!({
                "startS": n.start as f64 / f64::from(rate),
                "endS": n.end as f64 / f64::from(rate),
                "pitchHz": n.pitch,
                "levelDb": n.spectrum.level_db,
                "attackMs": n.attack_ms,
            })
        })
        .collect();
    let take_bytes = std::fs::read(input).map_err(|e| format!("{input}: {e}"))?;
    let take_hash: String = Sha256::digest(&take_bytes).iter().map(|b| format!("{b:02x}")).collect();
    // File names only: a recipe may be shared.
    let file_name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned());
    let sound = options.sound.as_ref().map(|s| json!({ "id": s.id, "hash": document::model_hash(&s.model) }));
    let recipe = json!({
        "take": file_name(Path::new(input)),
        "takeSha256": take_hash,
        "sound": sound,
        "sampleRate": rate,
        "replay": args.get("replay").unwrap_or("auto"),
        "dry": args.flag("dry"),
        "controller": args.get("controller"),
        "timing": "next-tick-16",
        "version": env!("CARGO_PKG_VERSION"),
        "seconds": rendering.left.len() as f64 / f64::from(rate),
        "peak": rendering.peak(),
        "warnings": warnings,
        "notes": notes,
    });
    let recipe_path = out.with_extension("recipe.json");
    std::fs::write(&recipe_path, format!("{recipe:#}\n")).map_err(|e| format!("{}: {e}", recipe_path.display()))?;
    Ok(json!({ "wav": out, "recipe": recipe_path, "trace": compare::trace_path(&out), "result": recipe }))
}

fn play_demo(args: &Args) -> Result<Value, Failure> {
    let out = PathBuf::from(args.get("out").ok_or("missing --out".to_string())?);
    refuse_overwrite(args, &out)?;
    let library = library(args)?;
    let sounds = args.all("sound").map(|s| sound(&library, s)).collect::<Result<Vec<_>, _>>()?;
    let rate = args.get("rate").map_or(Ok(48_000), |r| r.parse().map_err(|_| format!("bad rate {r}")))?;
    if !(8_000..=192_000).contains(&rate) {
        return Err(format!("unsupported sample rate {rate}").into());
    }
    let played = demo::play(library, args.word(1, "piece")?, sounds, args.flag("alone"), rate)?;
    let peak = played.left.iter().chain(&played.right).fold(0.0f32, |m, s| m.max(s.abs()));
    let bytes = compare::wav_bytes(rate, &played.left, &played.right);
    std::fs::write(&out, bytes).map_err(|e| format!("{}: {e}", out.display()))?;
    let sounds: Vec<Value> = played.sounds.iter().map(|(id, at)| json!({ "sound": id, "fromS": at })).collect();
    let seconds = played.left.len() as f64 / f64::from(rate);
    Ok(json!({ "wav": out, "seconds": seconds, "peak": peak, "sounds": sounds }))
}

/// What `sound` is held against: the recordings, and the sound named by `--like`.
fn goal(args: &Args, library: &Library, source: &Sound) -> Result<fit::Goal, Failure> {
    let like = match args.get("like") {
        Some("none") => None,
        Some(name) => Some(sound(library, name)?),
        None => followed(library, source).cloned(),
    };
    let files = fit::files(args.all("recordings"))?;
    let like = like.as_ref().map(|s| (s.instrument.as_str(), &s.model));
    let mut goal = fit::Goal::new(&source.model, source.ref_note, &files, like)?;
    args.all("weigh").try_for_each(|text| goal.weigh(text))?;
    Ok(goal)
}

/// `key=value`, with the value put in the model.
fn set(model: &mut Model, change: &str) -> Result<(), Failure> {
    let (key, value) = change.split_once('=').ok_or(format!("{change}: expected key=value"))?;
    let value = document::parse_value(key, value)?;
    Ok(document::set_parameter(model, key, value)?)
}

fn score(args: &Args) -> Result<Value, Failure> {
    let library = library(args)?;
    args.word(1, "sound")?;
    let sounds = args.words[1..].iter().map(|w| sound(&library, w)).collect::<Result<Vec<Sound>, _>>()?;
    let mut judged = Vec::new();
    for (word, s) in args.words[1..].iter().zip(&sounds) {
        judged.push((word.clone(), s.model.clone()));
        for changes in args.all("try") {
            let mut model = s.model.clone();
            changes.split(',').try_for_each(|change| set(&mut model, change))?;
            judged.push((format!("{word} {changes}"), model));
        }
    }
    let step = args.get("step").map_or(Ok(2), str::parse).ok().filter(|s| (1..=24).contains(s));
    let step = step.ok_or("--step is 1 to 24".to_string())?;
    // All on the notes of the first: only then are the cards comparable.
    Ok(fit::score(&goal(args, &library, &sounds[0])?, &judged, step, args.flag("settle")))
}

fn describe<T>(table: &'static [ParamDesc<T>], prefix: &str) -> Value {
    table
        .iter()
        .map(|p| {
            json!({
                "key": format!("{prefix}{}", p.key), "unit": p.unit, "min": p.min, "max": p.max,
                "default": p.default, "scale": if p.log { "log" } else { "linear" }, "fit": p.fit,
                "appliesWith": p.applies_with, "choices": p.choices, "transition": "replace",
            })
        })
        .collect()
}

fn run(args: &Args) -> Result<Value, Failure> {
    Ok(match args.word(0, "command")? {
        "models" => json!([
            { "type": "spectral", "documents": true },
            { "type": "waveguide", "documents": true },
            { "type": "hybrid", "documents": true },
            { "type": "synth", "documents": true },
            { "type": "ewi", "documents": true },
        ]),
        "params" => match args.get("model").unwrap_or("spectral") {
            "spectral" => describe(SPECTRAL_PARAMS, ""),
            "waveguide" => describe(WAVEGUIDE_PARAMS, ""),
            "hybrid" => {
                let mut all = describe(HYBRID_PARAMS, "");
                for branch in [describe(WAVEGUIDE_PARAMS, "waveguide."), describe(SPECTRAL_PARAMS, "spectral.")] {
                    all.as_array_mut()
                        .into_iter()
                        .for_each(|a| a.extend(branch.as_array().cloned().unwrap_or_default()));
                }
                all
            }
            "synth" => {
                let mut all = describe(SYNTH_PARAMS, "");
                for part in [describe(LAYER_PARAMS, "layer1."), describe(ROUTE_PARAMS, "route1.")] {
                    all.as_array_mut().into_iter().for_each(|a| a.extend(part.as_array().cloned().unwrap_or_default()));
                }
                all
            }
            "ewi" => describe(EXT_PARAMS, ""),
            other => return Err(format!("unknown model {other}").into()),
        },
        "sounds" => library(args)?
            .iter()
            .map(|s| json!({ "id": s.id, "name": s.name, "engine": format!("{:?}", s.engine()).to_lowercase() }))
            .collect(),
        "export" => {
            let source = sound(&library(args)?, args.word(1, "sound")?)?;
            save_document(args, &document_of(args, &source)?, args.word(2, "output file")?)?
        }
        "validate" => {
            let doc = document::load(Path::new(args.word(1, "file")?))?;
            document::exercise(&doc.model, 48_000.0)?;
            json!({ "valid": true, "id": doc.id, "name": doc.name, "hash": doc.hash() })
        }
        "fork" => {
            let source = sound(&library(args)?, args.word(1, "sound")?)?;
            args.get("id").ok_or("a fork needs --id user:<name>".to_string())?;
            let mut doc = document_of(args, &source)?;
            for change in args.all("set") {
                let (key, value) = change.split_once('=').ok_or(format!("--set {change}: expected key=value"))?;
                let value = document::parse_value(key, value).map_err(|e| format!("--set {e}"))?;
                document::set_parameter(&mut doc.model, key, value)?;
                if key == "ref_note" {
                    doc.ref_note = value as u8;
                }
            }
            save_document(args, &doc, args.word(2, "output file")?)?
        }
        "render" => render(args)?,
        "demo" => play_demo(args)?,
        "compare" => {
            let a = compare::read(Path::new(args.word(1, "first render")?))?;
            let b = compare::read(Path::new(args.word(2, "second render")?))?;
            let report = compare::compare(&a, &b)?;
            let show =
                |d: &Option<compare::Divergence>| d.as_ref().map(|d| json!({ "at": d.index, "a": d.a, "b": d.b }));
            json!({
                "identical": report.identical(),
                "traced": report.traced,
                "firstEvent": show(&report.event),
                "firstTick": show(&report.tick),
                "firstFrame": show(&report.frame),
            })
        }
        "stability" => {
            let source = sound(&library(args)?, args.word(1, "sound")?)?;
            let step = args.get("step").map_or(Ok(2), str::parse).ok().filter(|s| (1..=24).contains(s));
            measure::stability(&source.model, source.ref_note, step.ok_or("--step is 1 to 24".to_string())?)
        }
        "registers" => {
            let source = sound(&library(args)?, args.word(1, "sound")?)?;
            let step = args.get("step").map_or(Ok(2), str::parse).ok().filter(|s| (1..=24).contains(s));
            measure::registers(&source.model, step.ok_or("--step is 1 to 24".to_string())?)
                .ok_or("only for waveguides, without a register hole and not bowed".to_string())?
        }
        "load" => {
            let library = library(args)?;
            let setups = args.words[1..].iter().map(|words| {
                let sounds: Vec<Sound> = words.split('+').map(|w| sound(&library, w)).collect::<Result<_, _>>()?;
                (sounds.len() <= 2)
                    .then_some(sounds)
                    .ok_or_else(|| Failure::from(format!("{words}: at most two parts")))
            });
            let setups: Vec<Vec<Sound>> = setups.collect::<Result<_, _>>()?;
            let number = |name: &str, default: f64, low: f64, high: f64| match args.get(name) {
                None => Ok(default),
                Some(text) => match text.parse::<f64>() {
                    Ok(n) if (low..=high).contains(&n) => Ok(n),
                    _ => Err(format!("--{name} must be {low} to {high}")),
                },
            };
            let options = load::Options {
                rate: number("rate", 48_000.0, 8_000.0, 192_000.0)? as u32,
                frames: number("frames", 64.0, 16.0, 4096.0)? as usize,
                seconds: number("seconds", 4.0, 0.1, 36_000.0)?,
                paced: args.flag("paced"),
                busy: args.flag("busy"),
                effects: args.flag("effects"),
            };
            load::load(&library, &setups, &options)?
        }
        "fit" => {
            yield_to_players(args);
            let library = library(args)?;
            let source = sound(&library, args.word(1, "sound")?)?;
            args.get("id").ok_or("a fitted sound needs --id user:<name>".to_string())?;
            let path = args.word(2, "output file")?;
            refuse_overwrite(args, Path::new(path))?;
            let doc = document_of(args, &source)?;
            let vary: Vec<&str> = args.all("vary").collect();
            let evaluations = args.get("evaluations").map_or(Ok(800), str::parse);
            let evaluations = evaluations.map_err(|_| "--evaluations: a number".to_string())?;
            let (fitted, mut report) = fit::fit(&doc, &vary, &goal(args, &library, &source)?, evaluations)?;
            // Nothing is written if the search found nothing better.
            report["document"] = fitted.map(|doc| save_document(args, &doc, path)).transpose()?.into();
            report
        }
        "score" => {
            yield_to_players(args);
            score(args)?
        }
        "diff" => {
            let library = library(args)?;
            let (a, b) = (sound(&library, args.word(1, "sound")?)?, sound(&library, args.word(2, "second sound")?)?);
            if a.engine() != b.engine() {
                return Err("the sounds are of different engines".to_string().into());
            }
            json!({ "changed": fit::changes(&a.model, &b.model), "source": fit::source(&a.model, &b.model) })
        }
        "sweep" => {
            // Its trials wait by themselves, so that cancelling works meanwhile.
            let job = Path::new(args.get("out").ok_or("missing --out".to_string())?);
            let jobs = match args.get("jobs") {
                Some(n) => n.parse().map_err(|_| format!("bad number of jobs {n}"))?,
                None => 2,
            };
            let results =
                workshop::sweep(Path::new(args.word(1, "spec")?), &library(args)?, job, jobs, !args.flag("no-wait"))?;
            if results["status"] == "failed" {
                return Err(Failure(results));
            }
            // The details of every trial are in the job folder.
            json!({
                "status": results["status"],
                "completed": results["completed"],
                "of": results["of"],
                "candidates": results["candidates"],
                "warnings": results["warnings"],
                "results": job.join("results.json"),
            })
        }
        "cancel" => workshop::cancel(Path::new(args.word(1, "job")?))?,
        "reproduce" => workshop::reproduce(Path::new(args.word(1, "job")?), args.word(2, "trial")?)?,
        "blind" => {
            let seed = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_nanos() as u64);
            let trials = args.words.get(2..).unwrap_or_default();
            let phrase = args.get("phrase").unwrap_or("train-0");
            if !phrase.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                return Err(format!("bad phrase name {phrase}").into());
            }
            workshop::blind(Path::new(args.word(1, "job")?), trials, phrase, seed)?
        }
        "promote" => {
            let id = args.get("id").ok_or("promoting needs --id user:<name>".to_string())?;
            let job = Path::new(args.word(1, "job")?);
            let doc = workshop::promoted(job, args.word(2, "trial")?, id, args.get("name"))?;
            if !document::valid_id(id, doc.model.kind()) {
                return Err(format!("{id}: {}", document::ID_FORM).into());
            }
            save_document(args, &doc, args.word(3, "output file")?)?
        }
        "take" => {
            let (action, input, output) =
                (args.word(1, "import or export-midi")?, args.word(2, "input")?, args.word(3, "output")?);
            refuse_overwrite(args, Path::new(output))?;
            let take = read_take(input)?;
            let bytes = match action {
                "import" => {
                    let mut bytes = Vec::new();
                    take.write(&mut bytes).map_err(|e| e.to_string())?;
                    bytes
                }
                "export-midi" => take.to_smf(),
                other => return Err(format!("unknown take command {other}").into()),
            };
            std::fs::write(output, bytes).map_err(|e| format!("{output}: {e}"))?;
            json!({ "written": output, "records": take.records.len(), "precisionUs": take.header.precision_us })
        }
        other => return Err(format!("unknown command {other}\n{USAGE}").into()),
    })
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if raw.first().is_none_or(|a| a == "--help" || a == "help") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let (value, code) = match Args::parse(raw.into_iter()).map_err(Failure::from).and_then(|a| run(&a)) {
        Ok(value) => (value, ExitCode::SUCCESS),
        Err(Failure(value)) => (value, ExitCode::FAILURE),
    };
    // A reader that stops early (`| head`) is not an error.
    let _ = writeln!(std::io::stdout(), "{value:#}");
    code
}
