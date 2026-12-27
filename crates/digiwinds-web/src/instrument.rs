//! The instrument in the page: one session and its stage, driven by protocol messages. It lives
//! in an AudioWorklet, so commands, state and audio share one thread.

use std::sync::{Arc, Mutex, PoisonError};

use digiwinds_app::library::Library;
use digiwinds_app::offline::{self, Options};
use digiwinds_app::protocol::{self, lock, Projection, Shared};
use digiwinds_app::session::{Outcome, Session, Setup};
use digiwinds_app::stage::{output_limiter, Stage};
use digiwinds_app::take::Take;
use digiwinds_core::synth::Limiter;
use serde_json::{json, Value};

/// Longest block rendered at once.
const BLOCK: usize = 2048;

pub struct Instrument {
    parts: [Shared; 1],
    stage: Stage,
    limiter: Limiter,
    told: Projection,
    rate: f32,
    pub left: Vec<f32>,
    pub right: Vec<f32>,
    midi_events: u64,
    frames: usize,
}

impl Instrument {
    pub fn new(rate: f32) -> Self {
        let library = Library::factory();
        let (session, stage, _) = Session::new(library, Setup::default(), rate);
        Self {
            parts: [Arc::new(Mutex::new(session))],
            stage,
            limiter: output_limiter(rate),
            told: Projection::default(),
            rate,
            left: vec![0.0; BLOCK],
            right: vec![0.0; BLOCK],
            midi_events: 0,
            frames: 0,
        }
    }

    /// A protocol command; `render` additionally renders a take offline into the audio buffers.
    pub fn command(&mut self, text: &str) -> Value {
        let mut reply = match self.act(text) {
            Ok(reply) => reply,
            Err(message) => json!({ "type": "error", "message": message }),
        };
        if let Some(id) = serde_json::from_str::<Value>(text).ok().and_then(|m| m.get("requestId").cloned()) {
            reply["requestId"] = id;
        }
        reply
    }

    fn act(&mut self, text: &str) -> Result<Value, String> {
        let msg: Value = serde_json::from_str(text).map_err(|e| format!("bad json: {e}"))?;
        if msg["type"] == "render" {
            return self.render_take(&msg);
        }
        let value = protocol::apply(&self.parts, &msg)?;
        if msg["type"] == "midi" {
            self.midi_events += 1;
        }
        Ok(match value {
            Value::Null => json!({ "type": "ack" }),
            value => json!({ "type": "ack", "value": value }),
        })
    }

    /// Renders a take (JSON lines) as `dw-lab render` does, with the sound it names or `sound`.
    fn render_take(&mut self, msg: &Value) -> Result<Value, String> {
        let text = msg["take"].as_str().ok_or("render needs a take")?;
        let take = Take::read(text.as_bytes())?;
        let session = lock(&self.parts[0]);
        let library = session.library();
        let sound = match msg["sound"].as_str() {
            Some(id) => Some(library.find(id).ok_or_else(|| format!("no sound {id}"))?.1.clone()),
            None => None,
        };
        let rate = msg["rate"].as_u64().map_or(self.rate as u32, |r| r.clamp(8_000, 192_000) as u32);
        let rendering = offline::render(&take, library, &Options { sample_rate: rate, sound, ..Options::default() })?;
        drop(session);
        let reply = json!({
            "type": "rendered",
            "frames": rendering.left.len(),
            "sampleRate": rate,
            "peak": rendering.peak(),
            "faults": rendering.faults,
        });
        (self.left, self.right) = (rendering.left, rendering.right);
        Ok(reply)
    }

    /// Lets the session work, and reports what changed since the last call.
    pub fn state(&mut self) -> Option<Value> {
        let (outcomes, shelf) = {
            let mut session = lock(&self.parts[0]);
            (session.tick(), session.shelf())
        };
        let mut notice = None;
        for outcome in outcomes {
            match outcome {
                Outcome::Notice(text) => notice = Some(text),
                // The page has no files: takes live as long as it does.
                Outcome::TakeReady(take) => shelf.lock().unwrap_or_else(PoisonError::into_inner).keep(take),
                _ => {}
            }
        }
        let meters = json!({
            "sampleRate": self.rate,
            "midiEvents": self.midi_events,
            "callbackFrames": self.frames,
        });
        let mut state = self.told.update(&self.parts, vec![("meters".into(), meters)]);
        if let Some(text) = notice {
            state.get_or_insert_with(|| json!({ "type": "state", "signals": {} }))["notice"] = text.into();
        }
        state
    }

    /// Renders the next `frames` of live audio into `left` and `right`.
    pub fn render(&mut self, frames: usize) {
        let frames = frames.min(BLOCK);
        self.frames = frames;
        self.left.resize(BLOCK, 0.0);
        self.right.resize(BLOCK, 0.0);
        self.stage.begin_callback();
        let (left, right) = (&mut self.left[..frames], &mut self.right[..frames]);
        self.stage.render(left, right);
        let volume = self.stage.volume();
        left.iter_mut().chain(right.iter_mut()).for_each(|s| *s *= volume);
        self.limiter.process(left, right);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use digiwinds_app::take::Record;

    #[test]
    fn a_fresh_instrument_plays_without_a_bank() {
        let mut instrument = Instrument::new(48_000.0);
        let first = instrument.state().unwrap();
        assert_eq!(first["signals"]["part1.sound"]["instrument"], "trumpet");
        for data in [[0xb0, 2, 100], [0x90, 62, 100]] {
            assert_eq!(instrument.command(&json!({ "type": "midi", "data": data }).to_string())["type"], "ack");
        }
        let loudest = (0..400).fold(0.0f32, |peak, _| {
            instrument.render(128);
            instrument.left[..128].iter().fold(peak, |m, s| m.max(s.abs()))
        });
        assert!(loudest > 0.01, "{loudest}");
        assert_eq!(instrument.state().unwrap()["signals"]["part1.input"], json!({ "breath": 100, "note": 62 }));
    }

    #[test]
    fn a_take_recorded_in_the_page_can_be_fetched_and_played() {
        let mut instrument = Instrument::new(48_000.0);
        let act = |instrument: &mut Instrument, command: Value| {
            let reply = instrument.command(&command.to_string());
            (0..40).for_each(|_| instrument.render(128));
            (reply, instrument.state().unwrap_or_default())
        };
        act(&mut instrument, json!({ "type": "record", "on": true }));
        for data in [[0xb0, 2, 100], [0x90, 62, 100], [0x80, 62, 0], [0xb0, 2, 0]] {
            act(&mut instrument, json!({ "type": "midi", "data": data }));
        }
        let (_, state) = act(&mut instrument, json!({ "type": "record", "on": false }));
        assert_eq!(state["signals"]["takes"][0]["notes"], 1, "{state}");
        let (reply, _) = act(&mut instrument, json!({ "type": "take.get", "name": "take-1", "requestId": 7 }));
        let take = Take::read(reply["value"].as_str().unwrap().as_bytes()).unwrap();
        // The keys of the page have their time, so the take can be rendered at any rate.
        let time = |r: &Record| match r {
            Record::Raw { t, .. } => Some(*t),
            _ => None,
        };
        let times: Vec<u64> = take.records.iter().filter_map(time).collect();
        assert!(times.windows(2).all(|t| t[1] > t[0]) && times.len() == 4, "{times:?}");
        let (reply, state) = act(&mut instrument, json!({ "type": "take.play" }));
        assert_eq!((&reply["type"], &state["signals"]["part1.settings"]["playing"]), (&json!("ack"), &json!("take-1")));
    }

    #[test]
    fn a_take_renders_and_a_bad_command_says_why() {
        let mut instrument = Instrument::new(48_000.0);
        let take = include_str!("../../../testdata/fixtures/phrase.jsonl");
        let reply = instrument.command(&json!({ "type": "render", "take": take, "sound": "clarinet" }).to_string());
        assert!(reply["peak"].as_f64().unwrap() > 0.01, "{reply}");
        assert_eq!(instrument.command("{\"type\":\"dance\"}")["type"], "error");
    }
}
