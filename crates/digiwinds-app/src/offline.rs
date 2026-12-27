//! Plays a take through the render implementation used live, without devices or clocks.
//!
//! Effective replay applies the recorded events at their recorded frames. Raw replay runs the
//! recorded source messages through the MIDI adapter again, placing each at the next control
//! tick at or after its time, as the live scheduler does.
//!
//! Effective replay also keeps the bend range that was in force, so a phrase keeps its pitch when
//! a sound's default changes or another sound is substituted. Raw replay uses the sound's own.

use digiwinds_core::perform::{Control, MidiAdapter, Tuning, Value};
use digiwinds_core::render::{Renderer, Voice};
use digiwinds_core::synth::{ControllerConfig, FxParams, CONTROL_FRAMES};

use crate::document;
use crate::library::{Library, Origin, Sound};
use crate::take::{Record, Take};

/// An event time within this of a tick falls on it (the live scheduler's tolerance).
const ON_TICK_FRAMES: f64 = 1e-3;
const MAX_SECONDS: f64 = 30.0 * 60.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Replay {
    /// The recorded effective events if there are any, else the raw input.
    #[default]
    Auto,
    Effective,
    Raw,
}

#[derive(Debug, Clone)]
pub struct Options {
    pub sample_rate: u32,
    pub replay: Replay,
    /// Plays this sound throughout instead of the recorded ones.
    pub sound: Option<Sound>,
    pub controller: Option<ControllerConfig>,
    pub fx: Option<FxParams>,
    /// Seconds rendered after the last record of a take without an end record.
    pub tail_s: f64,
    /// Largest number of frames per render call. Does not change the result.
    pub chunk: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            replay: Replay::Auto,
            sound: None,
            controller: None,
            fx: None,
            tail_s: 2.0,
            chunk: 256,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rendering {
    pub sample_rate: u32,
    pub left: Vec<f32>,
    pub right: Vec<f32>,
    /// What each value applied to the part was, and the frame it took effect at.
    pub events: Vec<(u64, Value)>,
    /// What the voice was given at each control tick.
    pub ticks: Vec<(u64, Control)>,
    pub faults: u32,
}

impl Rendering {
    pub fn peak(&self) -> f32 {
        self.left.iter().chain(&self.right).fold(0.0, |m, s| m.max(s.abs()))
    }
}

enum Action<'a> {
    Sound(&'a Record, f32),
    Controller(ControllerConfig),
    Fx(FxParams, bool),
    Tuning(Tuning),
    Value(Value),
    Raw([u8; 3]),
    Panic,
}

/// The sound a take's record names, from the record itself or the library.
pub fn recorded_sound(record: &Record, library: &Library) -> Result<Sound, String> {
    let Record::Sound { id, hash, document: doc, .. } = record else { return Err("not a sound record".into()) };
    if let Some(doc) = doc {
        let doc = document::from_value(doc.clone()).map_err(|e| format!("sound {id}: {e}"))?;
        return Ok(doc.into_sound(Origin::Factory));
    }
    let (_, sound) = library.find(id).ok_or_else(|| format!("the take needs the sound {id}, which is not here"))?;
    if hash.as_ref().is_some_and(|expected| *expected != document::model_hash(&sound.model)) {
        return Err(format!("the sound {id} has changed since the take was recorded"));
    }
    Ok(sound.clone())
}

pub fn render(take: &Take, library: &Library, options: &Options) -> Result<Rendering, String> {
    let rate = options.sample_rate;
    if !(8_000..=192_000).contains(&rate) {
        return Err(format!("unsupported sample rate {rate}"));
    }
    let has_events = take.records.iter().any(|r| matches!(r, Record::Event { .. }));
    let raw = match options.replay {
        Replay::Raw => true,
        Replay::Effective => false,
        Replay::Auto => !has_events,
    };
    if !raw && take.header.sample_rate != rate {
        return Err(format!(
            "the recorded events are at {} Hz; render at that rate or replay the raw input",
            take.header.sample_rate
        ));
    }
    // Frame numbers of settings records are in the header's rate.
    let convert = |frame: u64| match take.header.sample_rate {
        0 => frame,
        from if from == rate => frame,
        from => {
            let t = u128::from(frame) * u128::from(rate) / u128::from(from);
            (t as u64).next_multiple_of(CONTROL_FRAMES as u64)
        }
    };

    let mut actions: Vec<(u64, Action)> = Vec::new();
    let mut end = None;
    let mut first_sound = None;
    let mut recorded_range = None;
    for record in &take.records {
        let action = match record {
            Record::Sound { frame, bend_range, .. } => {
                if *frame == 0 && first_sound.is_none() {
                    if options.sound.is_none() {
                        first_sound = Some(recorded_sound(record, library)?);
                    }
                    recorded_range = Some(*bend_range);
                    continue;
                }
                (convert(*frame), Action::Sound(record, *bend_range))
            }
            Record::Controller { frame, config } => (convert(*frame), Action::Controller(*config)),
            Record::Fx { frame, fx, octave } => (convert(*frame), Action::Fx(*fx, *octave)),
            Record::Tuning { frame, tuning } => (convert(*frame), Action::Tuning(*tuning)),
            Record::Raw { t, m, .. } if raw => {
                let frames = *t as f64 * f64::from(rate) / 1e6;
                let tick = ((frames - ON_TICK_FRAMES) / CONTROL_FRAMES as f64).ceil().max(0.0);
                (tick as u64 * CONTROL_FRAMES as u64, Action::Raw(*m))
            }
            Record::Event { frame, value, .. } if !raw => (*frame, Action::Value(*value)),
            Record::Panic { frame } => (convert(*frame), Action::Panic),
            Record::End { frame } => {
                end = Some(convert(*frame));
                continue;
            }
            _ => continue,
        };
        actions.push(action);
    }
    // A switch of sound takes effect before the values of its tick; otherwise records at one
    // frame keep their order.
    actions.sort_by_key(|a| (a.0, !matches!(a.1, Action::Sound(..))));

    let sound = match (&options.sound, first_sound) {
        (Some(s), _) => s.clone(),
        (None, Some(s)) => s,
        (None, None) => return Err("the take names no sound; choose one".into()),
    };
    let last = actions.last().map_or(0, |a| a.0);
    let end = end.unwrap_or(last + (options.tail_s.max(0.0) * f64::from(rate)) as u64).max(last);
    if end as f64 > MAX_SECONDS * f64::from(rate) {
        return Err("the take is too long to render".into());
    }
    let end = end as usize;

    let mut renderer = Renderer::new(rate as f32, Voice::prepare(&sound.model, rate as f32));
    let mut adapter = MidiAdapter::default();
    let mut out = Rendering {
        sample_rate: rate,
        left: vec![0.0; end],
        right: vec![0.0; end],
        events: Vec::new(),
        ticks: Vec::with_capacity(end / CONTROL_FRAMES + 1),
        faults: 0,
    };
    let mut values = Vec::new();
    let mut model_range = sound.model.bend_range();
    // The player's own range, and what is applied in its absence.
    let mut player_range = None;
    let range =
        |player: Option<f32>, recorded: Option<f32>, model: f32| player.or(recorded.filter(|r| !raw && *r != model));
    if !raw && range(None, recorded_range, model_range).is_some() {
        renderer.apply(Value::BendRange(range(None, recorded_range, model_range)));
    }
    if raw {
        if let Some(config) = options.controller {
            adapter.set_config(config, |v| values.push(v));
        } else {
            adapter.reset(|v| values.push(v));
        }
        for v in values.drain(..) {
            renderer.apply(v);
        }
    }
    if let Some(fx) = options.fx {
        renderer.set_fx(fx);
    }

    let chunk = options.chunk.max(1);
    let mut actions = actions.into_iter().peekable();
    let mut pos = 0;
    while pos < end {
        while let Some((frame, action)) = actions.next_if(|a| a.0 <= pos as u64) {
            match action {
                Action::Sound(record, bend_range) => {
                    let previous = range(player_range, recorded_range, model_range);
                    recorded_range = Some(bend_range);
                    if options.sound.is_none() {
                        let sound = recorded_sound(record, library)?;
                        model_range = sound.model.bend_range();
                        drop(renderer.switch_now(Voice::prepare(&sound.model, rate as f32)));
                    }
                    let now = range(player_range, recorded_range, model_range);
                    if now != previous {
                        values.push(Value::BendRange(now));
                    }
                }
                Action::Controller(config) => {
                    if options.controller.is_none() {
                        adapter.set_config(config, |v| {
                            if raw {
                                values.push(v)
                            }
                        });
                    }
                }
                Action::Fx(fx, octave) => {
                    renderer.set_fx(options.fx.unwrap_or(fx));
                    renderer.set_octave(octave);
                }
                Action::Tuning(tuning) => renderer.set_tuning(tuning),
                Action::Value(Value::BendRange(player)) => {
                    player_range = player;
                    values.push(Value::BendRange(range(player, recorded_range, model_range)));
                }
                Action::Value(v) => values.push(v),
                Action::Raw(m) => adapter.decode(m[0], m[1], m[2], |v| values.push(v)),
                Action::Panic => {
                    renderer.panic();
                    adapter.reset(|v| {
                        if raw {
                            values.push(v)
                        }
                    });
                }
            }
            for v in values.drain(..) {
                out.events.push((frame, v));
                renderer.apply(v);
            }
        }
        let next = actions.peek().map_or(end, |a| (a.0 as usize).min(end));
        let stop = next.min(pos.saturating_add(chunk));
        let ticks = &mut out.ticks;
        renderer.render_with(&mut out.left[pos..stop], &mut out.right[pos..stop], |frame, ctl| {
            ticks.push((frame, *ctl));
        });
        pos = stop;
    }
    out.faults = renderer.faults();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::take::Header;

    fn phrase() -> Take {
        Take::read(include_bytes!("../../../testdata/fixtures/phrase.jsonl").as_slice()).unwrap()
    }

    fn with_sound(rate: u32, id: &str) -> Options {
        let sound = Library::factory().find(id).unwrap().1.clone();
        Options { sample_rate: rate, sound: Some(sound), ..Options::default() }
    }

    #[test]
    fn the_phrase_replays_identically_for_every_chunk_size() {
        let library = Library::factory();
        for rate in [44_100, 48_000] {
            for id in ["clarinet", "waveguide:clarinet"] {
                let options = with_sound(rate, id);
                let reference = render(&phrase(), &library, &Options { chunk: 16, ..options.clone() }).unwrap();
                assert!(reference.peak() > 0.05 && reference.faults == 0);
                for chunk in [1, 63, 127, 441, usize::MAX] {
                    let other = render(&phrase(), &library, &Options { chunk, ..options.clone() }).unwrap();
                    assert!(other == reference, "{id} at {rate} Hz differs with chunk {chunk}");
                }
            }
        }
    }

    #[test]
    fn effective_replay_reproduces_raw_replay() {
        let library = Library::factory();
        let raw = render(&phrase(), &library, &with_sound(48_000, "clarinet")).unwrap();
        let mut take = Take::new(Header::new(48_000, 1, "script", true));
        take.records.push(Record::Sound {
            frame: 0,
            id: "clarinet".into(),
            hash: None,
            document: None,
            bend_range: 2.0,
        });
        // The adapter's initial settings are applied before the first tick in both.
        let mut adapter = MidiAdapter::default();
        let mut initial = Vec::new();
        adapter.reset(|v| initial.push(v));
        take.records.extend(initial.into_iter().map(|value| Record::Event { frame: 0, ord: 0, value }));
        take.records.extend(raw.events.iter().map(|&(frame, value)| Record::Event { frame, ord: 0, value }));
        take.records.push(Record::End { frame: raw.left.len() as u64 });
        let effective = render(&take, &library, &Options::default()).unwrap();
        assert_eq!(effective.ticks, raw.ticks);
        assert!(effective.left == raw.left && effective.right == raw.right);
    }

    #[test]
    fn a_substituted_sound_keeps_the_recorded_bend_range() {
        let mut take = Take::new(Header::new(48_000, 1, "live", true));
        take.records.push(Record::Sound { frame: 0, id: "flute".into(), hash: None, document: None, bend_range: 7.0 });
        take.records.push(Record::Event { frame: 0, ord: 0, value: Value::BendRange(None) });
        take.records.push(Record::Event { frame: 0, ord: 1, value: Value::Bend(1.0) });
        take.records.push(Record::End { frame: 32 });
        let out = render(&take, &Library::factory(), &with_sound(48_000, "clarinet")).unwrap();
        assert_eq!(out.ticks[0].1.bend_semitones(2.0), 7.0);
    }

    #[test]
    fn recorded_events_are_not_reinterpreted_at_another_rate() {
        let mut take = Take::new(Header::new(48_000, 1, "live", true));
        take.records.push(Record::Sound { frame: 0, id: "flute".into(), hash: None, document: None, bend_range: 2.0 });
        take.records.push(Record::Event { frame: 0, ord: 0, value: Value::Breath(0.5) });
        let options = Options { sample_rate: 44_100, ..Options::default() };
        assert!(render(&take, &Library::factory(), &options).is_err());
    }
}
