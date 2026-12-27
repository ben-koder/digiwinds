//! The work on a sound, through the executable and in fresh processes: export a sound,
//! render it, fork it with one change, compare, and fail an edit without harming the saved file.

use std::path::Path;
use std::process::Command;

use serde_json::Value;

fn lab(dir: &Path, args: &[&str]) -> (bool, Value) {
    let out = Command::new(env!("CARGO_BIN_EXE_dw-lab")).args(args).current_dir(dir).output().unwrap();
    let json = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    (out.status.success(), json)
}

fn ok(dir: &Path, args: &[&str]) -> Value {
    let (success, json) = lab(dir, args);
    assert!(success, "{args:?}: {json}");
    json
}

#[test]
fn export_render_fork_and_compare() {
    let dir = std::env::temp_dir().join(format!("dw-lab-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let phrase = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/fixtures/phrase.jsonl");

    ok(&dir, &["export", "clarinet", "base.json"]);
    let built_in = ok(&dir, &["render", phrase, "--sound", "clarinet", "--out", "built-in.wav"]);
    assert!(built_in["result"]["peak"].as_f64().unwrap() > 0.05);
    ok(&dir, &["render", phrase, "--sound", "base.json", "--out", "base.wav"]);
    assert_eq!(ok(&dir, &["compare", "built-in.wav", "base.wav"])["identical"], true);

    ok(&dir, &["fork", "base.json", "soft.json", "--id", "user:soft", "--set", "soft_brightness=0.6"]);
    ok(&dir, &["render", phrase, "--sound", "soft.json", "--out", "soft.wav"]);
    let report = ok(&dir, &["compare", "base.wav", "soft.wav"]);
    assert_eq!(report["identical"], false);
    assert!(report["firstEvent"].is_null() && report["firstTick"].is_null());
    assert!(report["firstFrame"]["at"].as_u64().is_some());

    let saved = std::fs::read(dir.join("soft.json")).unwrap();
    let (success, failure) =
        lab(&dir, &["fork", "base.json", "soft.json", "--id", "user:soft", "--set", "slope=99", "--force"]);
    assert!(!success);
    assert_eq!(failure["issues"][0]["path"], "parameters.slope");
    assert_eq!(std::fs::read(dir.join("soft.json")).unwrap(), saved);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_sweep_finds_the_value_behind_a_reference_and_can_be_repeated() {
    let dir = std::env::temp_dir().join(format!("dw-lab-sweep-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let phrase = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/fixtures/phrase.jsonl");
    std::fs::copy(phrase, dir.join("phrase.jsonl")).unwrap();

    // The "recording" is the clarinet with one value the sweep has to find again.
    ok(&dir, &["fork", "clarinet", "target.json", "--id", "user:target", "--set", "soft_brightness=0.6"]);
    ok(&dir, &["render", "phrase.jsonl", "--sound", "target.json", "--out", "target.wav"]);
    let spec = serde_json::json!({
        "version": 1,
        "base": "clarinet",
        "vary": { "soft_brightness": [0.6, 1.0] },
        "train": [{ "take": "phrase.jsonl", "reference": "target.wav" }],
    });
    std::fs::write(dir.join("spec.json"), spec.to_string()).unwrap();

    let results = ok(&dir, &["sweep", "spec.json", "--out", "job", "--jobs", "8"]);
    assert_eq!((results["status"].as_str(), results["completed"].as_u64()), (Some("complete"), Some(3)));
    let best = results["candidates"].as_array().unwrap();
    assert_eq!(best.len(), 1, "{results}");
    assert_eq!(best[0]["trial"], 1);
    assert!(best[0]["train"]["harmonicDistanceDb"].as_f64().unwrap() < 0.01);

    // The job folder is enough by itself.
    std::fs::remove_file(dir.join("target.wav")).unwrap();
    std::fs::remove_file(dir.join("phrase.jsonl")).unwrap();
    assert_eq!(ok(&dir, &["reproduce", "job", "1"])["identical"], true);
    ok(&dir, &["promote", "job", "1", "won.json", "--id", "user:won"]);
    let hash = |file: &str| ok(&dir, &["validate", file])["hash"].clone();
    assert_eq!(hash("won.json"), hash("target.json"));

    let blind = ok(&dir, &["blind", "job", "0", "1"]);
    assert_eq!(blind["files"].as_array().unwrap().len(), 2);
    assert!(!lab(&dir, &["blind", "job", "0", "9"]).0);
    assert!(!lab(&dir, &["sweep", "spec.json", "--out", "job"]).0, "a job folder is not reused");

    // Without a reference nothing is ranked; an impossible value writes nothing.
    std::fs::copy(phrase, dir.join("phrase.jsonl")).unwrap();
    let bare = serde_json::json!({
        "version": 1, "base": "clarinet", "vary": { "slope": [99] }, "train": [{ "take": "phrase.jsonl" }],
    });
    std::fs::write(dir.join("bad.json"), bare.to_string()).unwrap();
    assert!(!lab(&dir, &["sweep", "bad.json", "--out", "bad-job"]).0);
    assert!(!dir.join("bad-job").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_fit_moves_a_sound_to_its_recording_and_stability_says_what_fails() {
    let dir = std::env::temp_dir().join(format!("dw-lab-fit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Five held notes, tongued apart, as a chromatic scale is recorded.
    let mut take = String::from(
        "{\"format\":\"digiwinds-take\",\"version\":1,\"sampleRate\":0,\"precisionUs\":1,\"source\":\"script\",\"exactStart\":true}\n",
    );
    for (i, note) in [55, 60, 65, 70, 75].into_iter().enumerate() {
        let at = 20_000 + 1_500_000 * i;
        for (t, m) in
            [(0, [176, 2, 85]), (9_000, [144, note, 100]), (1_100_000, [176, 2, 0]), (1_101_000, [128, note, 0])]
        {
            take += &format!("{{\"r\":\"raw\",\"t\":{},\"m\":{m:?}}}\n", at + t);
        }
    }
    std::fs::write(dir.join("scale.jsonl"), take).unwrap();
    let slope = |file: &str| -> f64 {
        let doc: Value = serde_json::from_slice(&std::fs::read(dir.join(file)).unwrap()).unwrap();
        doc["parameters"]["slope"].as_f64().unwrap()
    };

    ok(&dir, &["export", "clarinet", "base.json"]);
    let wanted = slope("base.json") + 0.5;
    ok(&dir, &["fork", "base.json", "target.json", "--id", "user:target", "--set", &format!("slope={wanted}")]);
    ok(&dir, &["render", "scale.jsonl", "--sound", "target.json", "--out", "target.mf.wav"]);
    let fit = ["fit", "base.json", "fitted.json", "--recordings", "target.mf.wav", "--id", "user:fitted"];
    let fit = [&fit[..], &["--evaluations", "80", "--weigh", "tone=10"]].concat();
    // This clarinet is slow to speak at a soft breath, whatever its slope.
    let fit = [&fit[..], &["--weigh", "starts missed=0"]].concat();
    let range = format!("slope={}..{}", wanted - 1.0, wanted + 1.0);
    let report = ok(&dir, &[&fit[..], &["--vary", &range]].concat());
    let tone = |report: &Value, sound: usize| {
        let line = report["lines"].as_array().unwrap().iter().find(|l| l["what"] == "tone").unwrap();
        line["values"][sound].as_f64().unwrap()
    };
    // The room and the drift of the rendered "recording" remain.
    assert!(tone(&report, 1) < 0.7 * tone(&report, 0), "{report}");
    assert_eq!((report["improved"].as_bool(), report["recordedNotes"].as_u64()), (Some(true), Some(5)));
    // Slope and breath can stand in for each other a little.
    assert!((slope("fitted.json") - wanted).abs() < 0.25, "{report}");
    assert!(!lab(&dir, &[&fit[..], &["--vary", "slope"]].concat()).0, "a saved sound is not overwritten");
    assert!(!lab(&dir, &["fit", "base.json", "no.json", "--id", "user:no", "--vary", "nonsense"]).0);
    // What every candidate has worked out for it cannot be searched as well.
    assert!(!lab(&dir, &["fit", "waveguide:flute", "no.json", "--id", "user:no", "--vary", "gain"]).0);
    assert!(!dir.join("no.json").exists());

    // The same card again, for the sound as it was, a variant of it, and the one that is wanted.
    let score = ["score", "base.json", "target.json", "--recordings", "target.mf.wav", "--step", "12"];
    let cards = ok(&dir, &[&score[..], &["--try", &format!("slope={wanted}"), "--weigh", "noise=0"]].concat());
    assert_eq!(cards["sounds"].as_array().unwrap().len(), 4, "{cards}");
    assert!((tone(&cards, 1) - tone(&cards, 2)).abs() < 0.01 && tone(&cards, 1) < tone(&cards, 0), "{cards}");
    assert!(!lab(&dir, &["score", "base.json", "--weigh", "nonsense=2"]).0);
    let diff = ok(&dir, &["diff", "base.json", "target.json"]);
    assert_eq!((diff["changed"].as_array().unwrap().len(), &diff["changed"][0]["key"]), (1, &"slope".into()));

    let stability = ok(&dir, &["stability", "fitted.json", "--step", "12"]);
    assert!(stability["failingPercent"].as_f64().unwrap() < 10.0, "{stability}");
    assert!(stability["slurDipDb"]["steps"].as_f64().is_some() && stability["attackSurgeDb"].as_f64().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn registers_are_told_without_playing() {
    let dir = std::env::temp_dir();
    let alto = ok(&dir, &["registers", "waveguide:alto-sax", "--step", "4"]);
    // The octave of its low notes grows faster than the notes themselves.
    assert!(alto["rivalLeadsPercent"].as_f64().unwrap() > 10.0, "{alto}");
    let low = &alto["notes"][0];
    assert!((low["rivalTimesNote"][4].as_f64().unwrap() - 2.0).abs() < 0.1, "{low}");
    let clarinet = ok(&dir, &["registers", "waveguide:clarinet"]);
    assert_eq!((clarinet["rivalLeadsPercent"].as_f64(), clarinet["silentPercent"].as_f64()), (Some(0.0), Some(0.0)));
    assert!(!lab(&dir, &["registers", "clarinet"]).0, "a spectral sound has none");
}

#[test]
fn the_load_test_reports_time_and_level_of_two_parts() {
    let dir = std::env::temp_dir();
    let report = ok(&dir, &["load", "clarinet+waveguide:flute", "--seconds", "1", "--busy", "--effects"]);
    let run = &report["runs"][0];
    assert_eq!(run["faults"], 0);
    assert_eq!(run["peakDbfs"].as_array().unwrap().len(), 2);
    assert!(run["maxPercent"].as_f64() >= run["medianPercent"].as_f64());
    assert!(run["sumPeakDbfs"].as_f64().unwrap() > -40.0, "{run}");
    assert!(!lab(&dir, &["load", "a+b+c"]).0);
    assert!(!lab(&dir, &["load", "flute", "--frames", "0"]).0);
}

#[test]
fn a_piece_of_the_demo_is_rendered_with_one_instrument_after_the_other() {
    let dir = std::env::temp_dir().join(format!("dw-lab-demo-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let play = ["demo", "saints", "--out", "saints.wav", "--rate", "16000"];
    let report = ok(&dir, &[&play[..], &["--sound", "trumpet", "--sound", "waveguide:clarinet"]].concat());
    assert_eq!(report["sounds"][1]["sound"], "waveguide:clarinet");
    let peak = report["peak"].as_f64().unwrap();
    assert!((0.1..1.0).contains(&peak) && report["seconds"].as_f64().unwrap() > 60.0, "{report}");
    assert!(!lab(&dir, &["demo", "silence", "--out", "no.wav"]).0);
    std::fs::remove_dir_all(dir).unwrap();
}
