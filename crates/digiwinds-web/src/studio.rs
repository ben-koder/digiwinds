//! The analysis bench of the designer: renders a sound over a phrase and measures it, beside a
//! recording if one was given. It holds no state of the instrument and runs in its own worker,
//! so measuring never disturbs playing.

use digiwinds_app::document;
use digiwinds_app::library::{Library, Origin, Sound};
use digiwinds_app::measure::{card, measure, stability, MAX_HZ};
use digiwinds_app::offline::{self, Options};
use digiwinds_app::take::{Header, Record, Take};
use digiwinds_core::analysis::card::TOP_HZ;
use digiwinds_core::analysis::measured;
use digiwinds_core::analysis::note::{analyze_notes, Note};
use serde_json::{json, Value};

/// The self-made test phrase, played when there is nothing else to play.
const PHRASE: &str = include_str!("../../../testdata/fixtures/phrase.jsonl");
/// Longest recording taken in, in seconds.
const MAX_SECONDS: f32 = 60.0;
const HARMONICS: usize = 32;
const FFT: usize = 2048;
const COLUMNS: usize = 300;
const BANDS: usize = 64;

struct Reference {
    notes: Vec<Note>,
    samples: Vec<f32>,
    rate: f32,
}

#[derive(Default)]
pub struct Studio {
    library: Option<Library>,
    reference: Option<Reference>,
    pub left: Vec<f32>,
    pub right: Vec<f32>,
}

impl Studio {
    /// Takes in the recording to compare with (mono), or forgets it if empty.
    pub fn reference(&mut self, samples: &[f32], rate: f32) -> Value {
        self.reference = None;
        if samples.is_empty() {
            return Value::Null;
        }
        if !(8_000.0..=192_000.0).contains(&rate) || samples.len() as f32 > MAX_SECONDS * rate {
            return json!({ "error": format!("a recording is at most {MAX_SECONDS} s, at 8 to 192 kHz") });
        }
        let notes = analyze_notes(samples, rate, MAX_HZ);
        if notes.is_empty() {
            return json!({ "error": "no note was found in the recording" });
        }
        let out = analysis(samples, rate, &notes);
        self.reference = Some(Reference { notes, samples: samples.to_vec(), rate });
        out
    }

    /// Renders and measures. The request names `document` or `sound`, and may change parameters
    /// with `values` for this measurement only. It plays `take` (JSON lines), else the notes of
    /// the recording with `breath`, else the test phrase. With `stability: true` it reports
    /// instead whether the sound stays on its notes; with `card: true`, everything there is to
    /// measure about how it plays, against the recording too, whose file name (`recording`) may
    /// tell how loud it was played.
    pub fn measure(&mut self, request: &str) -> Value {
        self.run(request).unwrap_or_else(|message| json!({ "error": message }))
    }

    fn run(&mut self, request: &str) -> Result<Value, String> {
        let request: Value = serde_json::from_str(request).map_err(|e| format!("bad json: {e}"))?;
        let library = self.library.get_or_insert_with(Library::factory);
        let mut sound: Sound = match request.get("document") {
            Some(saved) if !saved.is_null() => {
                document::from_value(saved.clone()).map_err(|e| e.to_string())?.into_sound(Origin::Factory)
            }
            _ => {
                let id = request["sound"].as_str().ok_or("name a document or a sound")?;
                library.find(id).ok_or_else(|| format!("no sound {id}"))?.1.clone()
            }
        };
        for (key, value) in request["values"].as_object().into_iter().flatten() {
            let value = value.as_f64().ok_or_else(|| format!("{key}: expected a number"))? as f32;
            document::set_parameter(&mut sound.model, key, value).map_err(|e| e.to_string())?;
        }
        if request["stability"] == true {
            // Every fifth note: a few seconds on one thread.
            return Ok(stability(&sound.model, sound.ref_note, 5));
        }
        if request["card"] == true {
            let name = request["recording"].as_str().unwrap_or("");
            let recorded = self.reference.as_ref().map(|r| measured(&r.samples, r.rate, name, TOP_HZ));
            return Ok(card(library, &sound, &recorded.unwrap_or_default(), 3));
        }
        let breath = request["breath"].as_u64().unwrap_or(90).clamp(1, 127) as u8;
        let take = match (request["take"].as_str(), &self.reference) {
            (Some(text), _) => Take::read(text.as_bytes())?,
            (None, Some(reference)) => play(&reference.notes, reference.rate, breath),
            (None, None) => Take::read(PHRASE.as_bytes())?,
        };
        let options = Options { sound: Some(sound), ..Options::default() };
        let rendering = offline::render(&take, library, &options)?;
        let rate = rendering.sample_rate as f32;
        let mono: Vec<f32> = rendering.left.iter().zip(&rendering.right).map(|(l, r)| 0.5 * (l + r)).collect();
        let notes = analyze_notes(&mono, rate, MAX_HZ);
        let mut out = analysis(&mono, rate, &notes);
        out["peak"] = json!(rendering.peak());
        let mut problems = Vec::new();
        if rendering.peak() < 1e-4 {
            problems.push("the sound is silent".to_string());
        }
        if rendering.peak() > 1.0 {
            problems.push("the output exceeds full scale".to_string());
        }
        if rendering.faults > 0 {
            problems.push("the model produced values that are not finite".to_string());
        }
        if let Some(reference) = &self.reference {
            let measures = measure(&notes, &reference.notes);
            if measures.is_none() {
                problems.push(format!("{} notes against {} in the recording", notes.len(), reference.notes.len()));
            }
            out["measures"] = json!(measures);
        }
        out["problems"] = json!(problems);
        (self.left, self.right) = (rendering.left, rendering.right);
        Ok(out)
    }
}

/// The recording's notes as a performance, at one breath pressure.
fn play(notes: &[Note], rate: f32, breath: u8) -> Take {
    let mut take = Take::new(Header::new(0, 1, "script", true));
    let at = |frame: usize| (frame as f64 * 1e6 / f64::from(rate)) as u64;
    for note in notes {
        let (on, off) = (at(note.start), at(note.end));
        for (t, m) in [
            (on, [0xb0, 2, breath]),
            (on, [0x90, note.midi(), 100]),
            (off, [0x80, note.midi(), 0]),
            (off, [0xb0, 2, 0]),
        ] {
            take.records.push(Record::Raw { t, m, arrival: None });
        }
    }
    take
}

fn tenth(x: f32) -> f64 {
    (f64::from(x) * 10.0).round() / 10.0
}

fn analysis(samples: &[f32], rate: f32, notes: &[Note]) -> Value {
    let notes: Vec<Value> = notes
        .iter()
        .map(|n| {
            let s = &n.spectrum;
            let harmonics: Vec<f64> =
                (1..=s.harmonics.len().min(HARMONICS)).map(|k| tenth(s.relative_db(k).max(-80.0))).collect();
            json!({
                "start": f64::from(n.start as f32 / rate),
                "end": f64::from(n.end as f32 / rate),
                "midi": n.midi(),
                "cents": tenth(n.cents()),
                "levelDb": tenth(s.level_db),
                "attackMs": tenth(n.attack_ms),
                "noiseToToneDb": tenth(s.noise_to_tone_db()),
                "centroid": tenth(s.centroid()),
                "harmonicsDb": harmonics,
            })
        })
        .collect();
    let envelope: Vec<i32> = samples
        .chunks((rate / 100.0) as usize)
        .map(|c| {
            let power = c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32;
            (10.0 * power.max(1e-9).log10()).round() as i32
        })
        .collect();
    json!({
        "seconds": f64::from(samples.len() as f32 / rate),
        "notes": notes,
        "envelopeDb": envelope,
        "spectrogram": spectrogram(samples, rate),
    })
}

/// Columns over time of the level in bands spaced evenly in pitch, 60 Hz to 12 kHz, in dB.
fn spectrogram(samples: &[f32], rate: f32) -> Value {
    let hop = (samples.len() / COLUMNS).max(FFT / 4);
    let top = 12_000.0f32.min(rate / 2.0);
    let edge = |band: usize| 60.0 * (top / 60.0).powf(band as f32 / BANDS as f32);
    let bin = |hz: f32| ((hz * FFT as f32 / rate) as usize).min(FFT / 2 - 1);
    let columns: Vec<Vec<i32>> = (0..samples.len().saturating_sub(FFT))
        .step_by(hop)
        .map(|start| {
            let mut re: Vec<f32> = samples[start..start + FFT]
                .iter()
                .enumerate()
                .map(|(i, s)| s * (0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / FFT as f32).cos()))
                .collect();
            let mut im = vec![0.0; FFT];
            fft(&mut re, &mut im);
            (0..BANDS)
                .map(|band| {
                    let (low, high) = (bin(edge(band)), bin(edge(band + 1)));
                    let power = (low..=high).map(|k| re[k] * re[k] + im[k] * im[k]).fold(0.0, f32::max);
                    // A full-scale sine reads 0 dB.
                    (10.0 * (power * 16.0 / (FFT * FFT) as f32).max(1e-9).log10()).round() as i32
                })
                .collect()
        })
        .collect();
    json!({ "lowHz": 60.0, "highHz": top, "secondsPerColumn": f64::from(hop as f32 / rate), "columns": columns })
}

/// In-place radix-2 transform; the length is a power of two.
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let (sin, cos) = (-std::f32::consts::TAU / len as f32).sin_cos();
        for start in (0..n).step_by(len) {
            let (mut wr, mut wi) = (1.0, 0.0);
            for k in start..start + len / 2 {
                let m = k + len / 2;
                let (tr, ti) = (re[m] * wr - im[m] * wi, re[m] * wi + im[m] * wr);
                (re[m], im[m]) = (re[k] - tr, im[k] - ti);
                (re[k], im[k]) = (re[k] + tr, im[k] + ti);
                (wr, wi) = (wr * cos - wi * sin, wr * sin + wi * cos);
            }
        }
        len *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_lands_in_its_band() {
        let tone: Vec<f32> =
            (0..48_000).map(|i| (std::f32::consts::TAU * 1000.0 * i as f32 / 48_000.0).sin()).collect();
        let grid = spectrogram(&tone, 48_000.0);
        let column: Vec<i64> = grid["columns"][3].as_array().unwrap().iter().map(|v| v.as_i64().unwrap()).collect();
        let loudest = (0..BANDS).max_by_key(|&b| column[b]).unwrap();
        let low = 60.0 * (200.0f32).powf(loudest as f32 / BANDS as f32);
        assert!((850.0..1150.0).contains(&low) && column[loudest] >= -2, "{low} {}", column[loudest]);
    }

    /// The card works on the one thread there is, and a recording adds its lines.
    #[test]
    fn a_card_is_made_with_and_without_a_recording() {
        let mut studio = Studio::default();
        let request = |values: Value| {
            let more = json!({ "sound": "clarinet", "values": values, "card": true, "recording": "me.mf.wav" });
            more.to_string()
        };
        let value = |card: &Value, what: &str| {
            let line = card["lines"].as_array().unwrap().iter().find(|l| l["what"] == what).cloned();
            line.and_then(|l| l["values"][0].as_f64())
        };
        let alone = studio.measure(&request(json!({})));
        assert!(value(&alone, "out of tune").is_some() && value(&alone, "tone").is_none(), "{alone}");
        studio.measure(&json!({ "sound": "clarinet" }).to_string());
        let recording = studio.left.clone();
        studio.reference(&recording, 48_000.0);
        let same = studio.measure(&request(json!({})));
        let darker = studio.measure(&request(json!({ "cutoff_hz": 400.0 })));
        assert!(same["recordedNotes"].as_u64() > Some(0));
        assert!(value(&same, "tone").unwrap() + 1.0 < value(&darker, "tone").unwrap(), "{same} {darker}");
    }

    /// The designer's promise: a value can be found again from a recording of it.
    #[test]
    fn a_changed_value_is_recovered_from_a_recording_of_it() {
        let mut studio = Studio::default();
        let ask = |values: Value| json!({ "sound": "flute", "values": values }).to_string();
        let target = studio.measure(&ask(json!({ "cutoff_hz": 1200.0 })));
        assert!(target["problems"].as_array().unwrap().is_empty(), "{}", target["problems"]);
        let recording: Vec<f32> = studio.left.iter().zip(&studio.right).map(|(l, r)| 0.5 * (l + r)).collect();
        assert!(studio.reference(&recording, 48_000.0)["notes"].as_array().is_some());
        let distance = |studio: &mut Studio, hz: f32| {
            let out = studio.measure(&ask(json!({ "cutoff_hz": hz })));
            out["measures"]["harmonicDistanceDb"].as_f64().unwrap_or_else(|| panic!("{}", out["problems"]))
        };
        let tried = [600.0, 850.0, 1200.0, 1700.0, 2400.0];
        let found = tried.into_iter().min_by(|&a, &b| distance(&mut studio, a).total_cmp(&distance(&mut studio, b)));
        assert_eq!(found, Some(1200.0));
    }
}
