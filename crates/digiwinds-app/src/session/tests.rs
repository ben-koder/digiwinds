//! The session driving a stage through simulated audio callbacks.

use super::*;
use crate::offline::{self, Options};
use digiwinds_core::perform::{bend_add_message, Value};
use digiwinds_core::synth::GlideMode;

const SR: f32 = 48_000.0;

struct Rig {
    session: Session,
    stage: Stage,
    audio: Vec<[f32; 2]>,
    outcomes: Vec<Outcome>,
    panics: u32,
}

impl Rig {
    fn new(instrument: &str) -> Self {
        Self::with(Library::factory(), instrument)
    }

    fn with(library: Library, instrument: &str) -> Self {
        let setup = Setup { engine: EngineKind::Spectral, instrument: instrument.into(), ..Setup::default() };
        let (session, stage, _) = Session::new(library, setup, SR);
        Self { session, stage, audio: Vec::new(), outcomes: Vec::new(), panics: 0 }
    }

    /// One callback of `frames` frames.
    fn callback(&mut self, frames: usize) -> f32 {
        if self.stage.begin_callback() {
            self.panics += 1;
        }
        let [mut l, mut r] = [vec![0.0; frames], vec![0.0; frames]];
        self.stage.render(&mut l, &mut r);
        self.audio.extend(l.iter().zip(&r).map(|(&l, &r)| [l, r]));
        self.outcomes.extend(self.session.tick());
        l.iter().fold(0.0, |m, s| m.max(s.abs()))
    }

    /// Runs `ms` of audio in 64-frame callbacks and returns the peak.
    fn run(&mut self, ms: u32) -> f32 {
        (0..(ms * 48).div_ceil(64)).map(|_| self.callback(64)).fold(0.0, f32::max)
    }

    fn midi(&mut self, status: u8, d1: u8, d2: u8) {
        let at = self.audio.len() as u64 * 1_000_000 / 48_000;
        self.stage.midi(u32::from(status) | u32::from(d1) << 8 | u32::from(d2) << 16, Some(at));
    }

    fn play(&mut self, note: u8) {
        self.midi(0xb0, 2, 100);
        self.midi(0x90, note, 100);
    }

    fn take(&mut self) -> Take {
        self.session.stop_recording().unwrap();
        self.callback(64);
        let found = self.outcomes.iter().find_map(|o| match o {
            Outcome::TakeReady(t) => Some(t.clone()),
            _ => None,
        });
        found.expect("a take")
    }
}

#[test]
fn a_selection_is_pending_until_the_stage_has_it() {
    let mut rig = Rig::new("clarinet");
    let revision = rig.session.select(None, Some("flute"), Some(0)).unwrap();
    assert!(rig.session.snapshot().pending);
    assert!(rig.outcomes.is_empty());
    rig.run(10);
    assert_eq!((revision, rig.session.snapshot().pending), (1, false));
    let persisted = rig.outcomes.iter().any(|o| matches!(o, Outcome::Persist(s) if s.instrument == "flute"));
    assert!(persisted);
    assert_eq!(rig.session.select(None, Some("trumpet"), Some(0)), Err("the sound was changed in the meantime".into()));
    assert!(rig.session.select(None, Some("kazoo"), None).is_err());
    assert_eq!(rig.session.snapshot().setup.instrument, "flute");
}

#[test]
fn engines_follow_the_instrument() {
    let mut rig = Rig::new("clarinet");
    rig.session.select(Some(EngineKind::Waveguide), None, None).unwrap();
    assert_eq!(rig.session.sound().id, "waveguide:clarinet");
    rig.session.select(None, Some("dw-lyric-reed"), None).unwrap();
    assert_eq!(rig.session.sound().id, "synth:dw-lyric-reed", "the synth engine's comes first");
    rig.session.select(Some(EngineKind::Ewi), None, None).unwrap();
    assert_eq!(rig.session.sound().id, "ewi:dw-lyric-reed", "the same sound in the EWI engine");
    rig.session.select(Some(EngineKind::Waveguide), None, None).unwrap();
    assert_eq!(rig.session.sound().id, "waveguide:clarinet", "returns to what it played there");
}

#[test]
fn an_id_selects_that_very_sound_and_an_engine_returns_to_the_version_played_there() {
    let mut library = Library::factory();
    let mut mine = library.find("waveguide:flute").unwrap().1.clone();
    (mine.id, mine.instrument, mine.family) = ("user:mine".into(), "user:mine".into(), Some("flute".into()));
    library.add(mine);
    let mut rig = Rig::with(library, "clarinet");
    let mut chosen = |id: &str| {
        rig.session.select_id(id).unwrap();
        rig.session.sound().id.clone()
    };
    for id in ["waveguide:flute", "flute", "hybrid:dw-midnight-sax", "ewi:dw-lyric-reed", "user:mine"] {
        assert_eq!(chosen(id), id);
    }
    assert_eq!(chosen("spectral"), "flute");
    assert_eq!(chosen("flute-classic"), "flute-classic");
    assert_eq!(chosen("waveguide"), "user:mine");
    assert_eq!(chosen("spectral"), "flute-classic");
    // Another instrument takes its other engines along.
    assert_eq!(chosen("clarinet"), "clarinet");
    assert_eq!(chosen("waveguide"), "waveguide:clarinet");
    assert!(rig.session.select_id("kazoo").is_err());
}

#[test]
fn rapid_selection_keeps_the_newest_and_leaks_nothing() {
    let mut rig = Rig::new("clarinet");
    rig.play(62);
    for i in 0..200 {
        let name = ["flute", "trumpet", "clarinet"][i % 3];
        // A full queue refuses the request and changes nothing.
        let before = rig.session.snapshot();
        if rig.session.select(None, Some(name), None).is_err() {
            assert_eq!(rig.session.snapshot(), before);
        }
        if i % 7 == 0 {
            rig.callback(64);
        }
    }
    rig.session.select(None, Some("tenor-sax"), None).unwrap_or_else(|_| {
        rig.callback(64);
        rig.session.select(None, Some("tenor-sax"), None).unwrap()
    });
    for _ in 0..50 {
        rig.callback(64);
    }
    assert!(!rig.session.snapshot().pending);
    assert_eq!(rig.session.sound().id, "tenor-sax");
    assert!(!rig.stage.renderer().part().gate, "a switch needs a fresh attack");
    rig.play(62);
    assert!(rig.run(100) > 0.01);
}

#[test]
fn switching_at_rest_shows_as_pending_and_can_be_cancelled_or_forced() {
    let mut rig = Rig::new("clarinet");
    rig.session.set_switch_at_rest(true);
    rig.play(62);
    rig.run(50);
    rig.session.select(None, Some("flute"), None).unwrap();
    rig.run(500);
    assert!(rig.session.snapshot().pending && rig.stage.renderer().part().gate);
    rig.session.cancel_switch().unwrap();
    rig.run(10);
    let snapshot = rig.session.snapshot();
    assert_eq!((snapshot.pending, snapshot.setup.instrument.as_str()), (false, "clarinet"));
    rig.session.select(None, Some("flute"), None).unwrap();
    rig.session.switch_now().unwrap();
    rig.run(10);
    assert!(!rig.session.snapshot().pending);
}

#[test]
fn panic_works_with_full_queues_and_needs_fresh_playing() {
    let mut rig = Rig::new("clarinet");
    rig.play(62);
    assert!(rig.run(100) > 0.01);
    while rig.session.midi(0xb0 | 2 << 8 | 110 << 16).is_ok() {}
    assert!(rig.session.midi(0x90 | 64 << 8 | 100 << 16).is_err());
    rig.session.panic();
    assert_eq!(rig.run(200), 0.0, "silence at once, and queued keys stay dead");
    assert_eq!(rig.panics, 1);
    assert!(!rig.stage.renderer().part().gate);
    rig.play(62);
    assert!(rig.run(100) > 0.01);
}

#[test]
fn audition_plays_only_on_an_idle_part_and_the_player_preempts_it() {
    let mut rig = Rig::new("clarinet");
    rig.session.audition().unwrap();
    assert!(rig.run(100) > 0.01);
    rig.midi(0xb0, 2, 0);
    assert!(rig.run(100) > 0.01, "idle breath does not choke the audition");
    rig.run(600);
    assert!(!rig.stage.renderer().part().gate, "it ends by itself");
    rig.session.audition().unwrap();
    rig.run(20);
    rig.play(74);
    rig.run(20);
    assert_eq!(rig.stage.renderer().part().note(), 74);
    rig.session.audition().unwrap();
    rig.run(600);
    assert_eq!(rig.stage.renderer().part().note(), 74);
}

/// A performance with everything a take must reproduce, in uneven callbacks.
fn record_a_performance(rig: &mut Rig) -> (Take, usize) {
    // Earlier playing must not matter to an exact take.
    rig.play(50);
    rig.run(200);
    rig.midi(0x80, 50, 0);
    rig.midi(0xb0, 2, 0);
    rig.run(300);
    rig.callback(63);
    rig.session.start_recording(rig.audio.len() as u64 * 1_000_000 / 48_000).unwrap();
    rig.stage.begin_callback();
    let start = (rig.stage.renderer().next_tick()) as usize;
    for (i, note) in [62u8, 64, 67, 72, 60].into_iter().enumerate() {
        rig.play(note);
        rig.callback(127);
        rig.midi(0xe0, 0, 70);
        rig.callback(441);
        rig.midi(0x80, note, 0);
        match i {
            1 => {
                rig.session.select(None, Some("flute"), None).unwrap();
            }
            2 => rig.session.panic(),
            3 => rig.session.set_fx(FxParams { mode: digiwinds_core::FxMode::Custom, ..FxParams::default() }).unwrap(),
            _ => {}
        }
        rig.callback(1);
        rig.callback(4096);
    }
    (rig.take(), start)
}

#[test]
fn a_live_take_re_renders_bit_identically() {
    let mut rig = Rig::new("clarinet");
    let (take, start) = record_a_performance(&mut rig);
    assert!(take.header.exact_start && take.gaps() == 0);
    let mut bytes = Vec::new();
    take.write(&mut bytes).unwrap();
    let take = Take::read(&bytes[..]).unwrap();
    let offline = offline::render(&take, &Library::factory(), &Options::default()).unwrap();
    let live = &rig.audio[start..start + offline.left.len()];
    let first = live.iter().zip(offline.left.iter().zip(&offline.right)).position(|(a, (l, r))| *a != [*l, *r]);
    assert_eq!(first, None, "of {} frames", live.len());
    assert!(offline.peak() > 0.01, "peak {}", offline.peak());
}

#[test]
fn loaded_sounds_of_every_engine_play_and_travel_with_the_take() {
    for factory in ["waveguide:clarinet", "hybrid:dw-midnight-sax", "ewi:dw-lyric-reed"] {
        let mut library = Library::factory();
        let source = library.find(factory).unwrap().1.clone();
        let doc = SoundDocument::new("user:mine", "Mine", None, source.ref_note, &source.model).unwrap();
        library.add(doc.into_sound(Origin::File("mine.json".into())));
        let mut rig = Rig::with(library, "clarinet");
        rig.session.select(None, Some("user:mine"), None).unwrap();
        assert_eq!(rig.session.sound().id, "user:mine", "{factory}");
        rig.run(20);
        let (take, start) = record_a_performance(&mut rig);
        // The reader has only the built-in sounds: this one comes out of the take.
        let offline = offline::render(&take, &Library::factory(), &Options::default()).unwrap();
        let live = &rig.audio[start..start + offline.left.len()];
        assert!(
            live.iter().zip(offline.left.iter().zip(&offline.right)).all(|(a, (l, r))| *a == [*l, *r]),
            "{factory}"
        );
        assert!(offline.peak() > 0.01, "{factory}: peak {}", offline.peak());
    }
}

#[test]
fn a_device_change_is_pending_until_the_host_is_done_and_the_newest_wins() {
    let mut rig = Rig::new("clarinet");
    let with = |buffer| DeviceSettings { buffer, ..DeviceSettings::default() };
    rig.session.set_devices(with(64));
    rig.session.request_devices(with(128));
    assert_eq!(rig.session.devices().pending, Some(with(128)));
    assert_eq!(rig.session.tick(), vec![Outcome::ApplyDevices(with(128))]);
    // Two more while the host is busy: only the last reaches it.
    rig.session.request_devices(with(256));
    rig.session.request_devices(with(512));
    assert!(rig.session.tick().is_empty());
    assert_eq!(rig.session.devices_applied(Ok(None)), vec![Outcome::PersistDevices(with(128))]);
    assert_eq!(rig.session.tick(), vec![Outcome::ApplyDevices(with(512))]);
    rig.session.devices_applied(Err("no such output".into()));
    let state = rig.session.devices();
    assert_eq!((state.active, state.pending, state.finished), (with(128), None, 2));
    assert_eq!(state.result, Err("no such output".into()));
    rig.run(1);
    assert!(rig.panics > 0, "the instrument is silenced first");
}

#[test]
fn the_tuning_moves_what_sounds_and_stays_in_the_take() {
    use digiwinds_core::analysis::yin;
    use digiwinds_core::perform::{Temperament, Tuning};
    // Every engine: A4 at 415 Hz, and in meantone from C the E a pure third over C.
    let heard = |instrument: &str, tuning: Tuning, note: u8| {
        let mut rig = Rig::new("clarinet");
        rig.session.select_id(instrument).unwrap();
        rig.session.set_tuning(tuning).unwrap();
        rig.run(20);
        rig.play(note);
        rig.run(900);
        let tail: Vec<f32> = rig.audio[rig.audio.len() - 16_000..].iter().map(|s| s[0]).collect();
        1200.0 * (yin(&tail, SR).expect("a pitch") / 440.0).log2()
    };
    for instrument in ["flute", "waveguide:clarinet", "waveguide:trumpet", "hybrid:alto-sax", "ewi:dw-lyric-reed"] {
        let plain = |note| heard(instrument, Tuning::default(), note);
        let low = Tuning { a4: 415, ..Tuning::default() };
        let moved = heard(instrument, low, 69) - plain(69);
        assert!((moved + 101.3).abs() < 6.0, "{instrument}: A4 moved by {moved} cents");
        let meantone = Tuning { temperament: Temperament::Meantone, ..Tuning::default() };
        // The third is pure, 13.7 cents narrower than the equal one.
        let third = (heard(instrument, meantone, 64) - plain(64)) - (heard(instrument, meantone, 60) - plain(60));
        assert!((third + 13.7).abs() < 6.0, "{instrument}: the third C-E changed by {third} cents");
    }

    let mut rig = Rig::new("clarinet");
    rig.session.set_tuning(Tuning { a4: 392, temperament: Temperament::Just, root: 5 }).unwrap();
    rig.run(10);
    rig.session.start_recording(rig.audio.len() as u64 * 1_000_000 / 48_000).unwrap();
    rig.stage.begin_callback();
    let start = rig.stage.renderer().next_tick() as usize;
    rig.play(62);
    rig.run(100);
    rig.session.set_tuning(Tuning { a4: 466, ..Tuning::default() }).unwrap();
    rig.run(100);
    let take = rig.take();
    let mut bytes = Vec::new();
    take.write(&mut bytes).unwrap();
    let take = Take::read(&bytes[..]).unwrap();
    let offline = offline::render(&take, &Library::factory(), &Options::default()).unwrap();
    let live = &rig.audio[start..start + offline.left.len()];
    assert!(live.iter().zip(&offline.left).all(|(a, l)| a[0] == *l) && offline.peak() > 0.01);
}

#[test]
fn a_pedal_bends_the_part_and_stays_in_the_take() {
    let mut rig = Rig::new("clarinet");
    rig.run(10);
    let at = rig.audio.len() as u64 * 1_000_000 / 48_000;
    rig.session.start_recording(at).unwrap();
    rig.stage.begin_callback();
    let start = rig.stage.renderer().next_tick() as usize;
    rig.play(62);
    rig.run(100);
    rig.stage.midi(bend_add_message(2.0), Some(at + 100_000));
    assert_eq!(rig.stage.renderer().part().bend_add, 2.0);
    rig.run(200);
    let take = rig.take();
    for replay in [offline::Replay::Raw, offline::Replay::Effective] {
        let options = Options { replay, ..Options::default() };
        let offline = offline::render(&take, &Library::factory(), &options).unwrap();
        let live = &rig.audio[start..start + offline.left.len()];
        if replay == offline::Replay::Effective {
            assert!(live.iter().zip(offline.left.iter().zip(&offline.right)).all(|(a, (l, r))| *a == [*l, *r]));
        }
        assert!(offline.events.iter().any(|(_, v)| *v == digiwinds_core::perform::Value::BendAdd(2.0)));
    }
    assert!(!take.to_smf().windows(3).any(|w| w[0] == 0xf4));
}

#[test]
fn one_part_is_not_disturbed_by_what_happens_to_another() {
    let phrase = |other: bool| {
        let (mut a, mut b) = (Rig::new("clarinet"), Rig::new("flute"));
        for rig in [&mut a, &mut b] {
            rig.run(10);
            rig.play(62);
        }
        for step in 0..60 {
            if other && step == 10 {
                a.session.select(None, Some("trumpet"), None).unwrap();
            }
            if other && step == 20 {
                // Far more than the queue holds.
                (0..1000).for_each(|_| drop(a.session.midi(0xb0)));
            }
            if other && step == 30 {
                a.session.panic();
            }
            a.run(5);
            b.run(5);
        }
        b.audio
    };
    assert_eq!(phrase(true), phrase(false));
}

#[test]
fn a_take_started_mid_note_says_it_is_approximate() {
    let mut rig = Rig::new("clarinet");
    rig.play(62);
    rig.run(100);
    rig.session.start_recording(0).unwrap();
    rig.run(100);
    assert!(!rig.take().header.exact_start);
}

#[test]
fn a_recorder_that_falls_behind_marks_the_gap() {
    let mut rig = Rig::new("clarinet");
    let plan = Plan { model: rig.session.sound().model.clone(), ..Plan::default() };
    let (mut stage, mut link) = Stage::with_capacity(SR, &plan, 8, 4);
    let voice = Voice::prepare(&plan.model, SR);
    assert!(link.commands.push(Command::Record { voice, at_us: 0 }).is_ok());
    stage.begin_callback();
    for i in 0..20 {
        stage.midi(0xb0 | 2 << 8 | i << 16, Some(0));
    }
    let drain = |link: &mut Link| std::iter::from_fn(|| link.captured.pop().ok()).collect::<Vec<_>>();
    drain(&mut link);
    stage.midi(0xb0 | 2 << 8, Some(1));
    assert!(matches!(drain(&mut link)[0], Captured::Gap { .. }));
    rig.run(1);
}

#[test]
fn a_stream_restart_never_brings_a_note_back_and_reapplies_the_plan() {
    let setup = Setup { engine: EngineKind::Spectral, instrument: "clarinet".into(), ..Setup::default() };
    let (mut session, stage, plan) = Session::new(Library::factory(), setup, SR);
    let mut rig = Rig::new("clarinet");
    rig.stage = stage;
    std::mem::swap(&mut rig.session, &mut session);
    rig.play(62);
    assert!(rig.run(100) > 0.01);
    rig.session.start_recording(0).unwrap();
    rig.run(10);
    rig.stage.restart_stream();
    assert_eq!(rig.run(200), 0.0);
    assert!(!rig.session.snapshot().recording, "a take ends with its stream");

    // A new rate: the latest choice is prepared for it, even one still queued.
    rig.session.select(None, Some("flute"), None).unwrap();
    rig.session.set_volume(40).unwrap();
    let desired = plan.lock().unwrap().clone();
    rig.stage.rebuild(44_100.0, &desired);
    rig.session.set_sample_rate(44_100.0);
    rig.run(10);
    assert!(!rig.session.snapshot().pending);
    assert_eq!(rig.stage.volume(), 0.25);
    assert_eq!(rig.stage.renderer().sample_rate(), 44_100.0);
    assert!(!rig.stage.renderer().part().gate);
    rig.play(62);
    assert!(rig.run(100) > 0.01);
}

#[test]
fn a_calibration_measures_the_player_and_the_next_note_uses_it() {
    let mut rig = Rig::new("flute");
    rig.session.calibrate().unwrap();
    for raw in [24, 25, 24] {
        rig.midi(0xb0, 2, raw);
    }
    rig.callback(64);
    rig.session.calibrate().unwrap();
    rig.midi(0xb0, 2, 30);
    rig.callback(64);
    assert!(rig.session.calibrate().is_err(), "too little breath");
    assert!(rig.session.calibration().is_some(), "and still measuring");
    rig.midi(0xb0, 2, 112);
    rig.callback(64);
    rig.session.calibrate().unwrap();
    let config = rig.session.snapshot().setup.controller;
    assert_eq!((config.breath_floor, config.breath_max), (27, 112));
    rig.callback(64);
    rig.midi(0xb0, 2, 112);
    rig.callback(64);
    let row = &rig.session.monitor()[0];
    assert_eq!((row.input.as_str(), row.raw, row.low, row.mapped.as_str()), ("CC 2 breath", 112, 24, "100 %"));
    assert!(rig.outcomes.iter().any(|o| matches!(o, Outcome::Persist(s) if s.controller.breath_max == 112)));
}

#[test]
fn a_take_plays_again_with_another_sound_until_the_player_begins() {
    let mut rig = Rig::new("clarinet");
    rig.session.start_recording(0).unwrap();
    rig.callback(64);
    rig.play(62);
    rig.run(200);
    rig.midi(0x80, 62, 0);
    rig.midi(0xb0, 2, 0);
    rig.run(100);
    let take = rig.take();
    rig.session.shelf().lock().unwrap().keep(take.clone());
    rig.outcomes.clear();
    rig.session.select(None, Some("flute"), None).unwrap();
    rig.run(500);

    // Recorded while it plays, the performance is the same.
    rig.session.start_recording(0).unwrap();
    rig.session.play_take(None).unwrap();
    assert!(rig.run(150) > 0.01);
    assert_eq!(rig.session.snapshot().playing.as_deref(), Some("take-1"));
    rig.run(1500);
    assert_eq!(rig.session.snapshot().playing, None);
    let keys = |take: &Take| {
        let of = |r: &Record| match r {
            Record::Event { frame, value: value @ (Value::KeyDown { .. } | Value::KeyUp { .. }), .. } => {
                Some((*frame, *value))
            }
            _ => None,
        };
        let all: Vec<_> = take.records.iter().filter_map(of).collect();
        let first = all[0].0;
        all.into_iter().map(|(f, v)| (f - first, v)).collect::<Vec<_>>()
    };
    assert_eq!(keys(&rig.take()), keys(&take));

    // Idle breath does not disturb a take; a key ends it and sounds at once.
    rig.session.play_take(Some("take-1")).unwrap();
    rig.run(100);
    rig.midi(0xb0, 2, 0);
    assert!(rig.stage.renderer().part().breath > 0.5);
    rig.play(70);
    assert_eq!(rig.stage.renderer().part().note(), 70);
    rig.run(20);
    assert_eq!(rig.session.snapshot().playing, None);
    // And a take does not cut off a player.
    rig.session.play_take(None).unwrap();
    rig.run(20);
    assert_eq!((rig.session.snapshot().playing, rig.stage.renderer().part().note()), (None, 70));
    assert!(rig.session.play_take(Some("other")).is_err());
}

#[test]
fn panic_ends_a_take_and_gives_it_back() {
    let mut rig = Rig::new("clarinet");
    rig.session
        .shelf()
        .lock()
        .unwrap()
        .keep(Take::read(include_bytes!("../../../../testdata/fixtures/phrase.jsonl").as_slice()).unwrap());
    for _ in 0..3 * PHRASES {
        rig.session.play_take(None).unwrap();
        rig.run(200);
        rig.session.panic();
        rig.callback(64);
        assert_eq!(rig.session.snapshot().playing, None);
        assert!(!rig.stage.renderer().part().gate);
    }
}

/// The pitches of the keys that go down, and how often the breath stops, in `audio` of a take.
fn pressed(take: &Take) -> Vec<f32> {
    let of = |r: &Record| match r {
        Record::Event { value: Value::KeyDown { pitch, .. }, .. } => Some(*pitch),
        _ => None,
    };
    take.records.iter().filter_map(of).collect()
}

#[test]
fn keys_are_played_by_a_simulated_player() {
    let mut rig = Rig::new("alto-sax");
    rig.session.start_recording(0).unwrap();
    rig.session.press(60, 0.6).unwrap();
    assert!(rig.run(300) > 0.01);
    assert_eq!((rig.session.held(), rig.session.breath() > 70), (Some(60), true));
    // Sliding to the next key slurs; the first one comes up and changes nothing.
    rig.session.press(62, 0.6).unwrap();
    rig.session.release(60).unwrap();
    rig.run(200);
    assert_eq!(rig.session.held(), Some(62));
    let soft = rig.stage.renderer().part().breath;
    rig.session.shape(1.0).unwrap();
    rig.run(200);
    assert!(rig.stage.renderer().part().breath > soft + 0.15);
    // A trill: back to the key that is still down.
    rig.session.press(64, 0.6).unwrap();
    rig.run(50);
    rig.session.release(64).unwrap();
    rig.run(50);
    rig.session.release(62).unwrap();
    rig.run(300);
    assert!(!rig.stage.renderer().part().gate && rig.stage.renderer().part().breath == 0.0);
    assert_eq!(rig.session.held(), None);
    assert_eq!(pressed(&rig.take()), [60.0, 62.0, 64.0, 62.0]);
    // A controller takes over at once, with the breath it has already sent.
    rig.session.press(60, 0.6).unwrap();
    rig.run(100);
    rig.play(70);
    rig.run(20);
    assert_eq!((rig.session.held(), rig.stage.renderer().part().note()), (Some(70), 70));
    assert!((rig.stage.renderer().part().breath - 100.0 / 127.0).abs() < 0.05);
    // And keeps the part while it holds a note.
    rig.session.press(50, 0.6).unwrap();
    rig.run(50);
    assert_eq!(rig.stage.renderer().part().note(), 70);
}

#[test]
fn a_piece_goes_on_while_the_instrument_changes() {
    let mut rig = Rig::new("flute");
    rig.session.play_piece("morning-mood").unwrap();
    rig.run(3000);
    let now = rig.session.performing().unwrap();
    assert_eq!((now.id.as_str(), now.yours), ("morning-mood", false));
    assert!((now.at_s - 3.0).abs() < 0.2 && rig.session.held().is_some_and(|n| n > 72), "{now:?}");
    // The new sound begins with the next note, in its own octave.
    for (sound, high) in [("trumpet", 83), ("waveguide:bassoon", 72), ("ewi:dw-lyric-reed", 96), ("flute", 94)] {
        rig.session.select_id(sound).unwrap();
        rig.run(400);
        assert!(!rig.session.snapshot().pending, "{sound} did not come in");
        assert!(rig.run(700) > 0.01, "{sound} is silent");
        assert!(rig.session.held().is_some_and(|n| n <= high), "{sound}: {:?}", rig.session.held());
    }
    rig.session.stop_playing().unwrap();
    rig.run(600);
    assert_eq!((rig.session.performing(), rig.session.held()), (None, None));
    assert!(!rig.stage.renderer().part().gate);
    assert!(rig.session.play_piece("silence").is_err());
}

#[test]
fn the_band_has_a_volume_beside_the_lead() {
    let level = |band: u8| {
        let mut rig = Rig::new("trumpet");
        // The band alone: the first bars of this piece.
        rig.session.set_band(band).unwrap();
        rig.session.play_piece("saints").unwrap();
        rig.run(2000);
        rig.audio.iter().map(|[l, r]| l * l + r * r).sum::<f32>().sqrt()
    };
    let [silent, half, full] = [level(0), level(40), level(80)];
    assert!(silent < 1e-6 && (full / half - 4.0).abs() < 0.2, "{silent} {half} {full}");
    // It moves while the piece plays, and is remembered.
    let mut rig = Rig::new("trumpet");
    rig.session.play_piece("saints").unwrap();
    rig.run(2000);
    rig.session.set_band(0).unwrap();
    rig.run(300);
    assert!(rig.run(500) < 1e-3);
    assert!(rig.outcomes.iter().any(|o| matches!(o, Outcome::Persist(s) if s.band == 0)));
}

#[test]
fn a_listener_can_take_the_tune_and_give_it_back() {
    let mut rig = Rig::new("trumpet");
    rig.session.play_piece("saints").unwrap();
    rig.run(6000);
    rig.play(70);
    rig.run(500);
    let now = rig.session.performing().unwrap();
    assert!(now.yours && rig.stage.renderer().part().note() == 70, "{now:?}");
    rig.midi(0x80, 70, 0);
    rig.midi(0xb0, 2, 0);
    rig.run(1000);
    assert!(rig.session.performing().unwrap().yours && !rig.stage.renderer().part().gate);
    // The band played on meanwhile.
    assert!(rig.run(300) > 0.01);
    rig.run(6000);
    assert!(!rig.session.performing().unwrap().yours);
    // The keys of a client can take it too.
    rig.session.press(65, 0.6).unwrap();
    rig.run(100);
    assert!(rig.session.performing().unwrap().yours && rig.session.held() == Some(65));
    // Panic ends everything, and nothing is lost on the way back.
    for _ in 0..2 * PHRASES {
        rig.session.panic();
        rig.callback(64);
        assert_eq!((rig.session.performing(), rig.session.held()), (None, None));
        rig.session.play_piece("saints").unwrap();
        rig.run(20);
    }
}

#[test]
fn a_preset_changes_what_it_names_and_leaves_the_rest() {
    let mut rig = Rig::new("clarinet");
    rig.session.set_volume(64).unwrap();
    let mut config = rig.session.snapshot().setup.controller;
    (config.glide_mode, config.breath_max) = (GlideMode::Always, 111);
    rig.session.set_controller(config).unwrap();
    let whole = rig.session.capture_preset(None, None).unwrap();
    let sound = rig.session.capture_preset(Some("Only the sound"), Some(&["sound"])).unwrap();
    let view = |rig: &Rig| rig.session.preset_view();
    assert_eq!((&view(&rig)["id"], &view(&rig)["changed"]), (&sound.as_str().into(), &false.into()));

    rig.session.select_id("flute").unwrap();
    config.glide_mode = GlideMode::Off;
    config.breath_max = 120;
    rig.session.set_controller(config).unwrap();
    assert_eq!(view(&rig)["changed"], true);
    rig.session.use_preset(&sound).unwrap();
    assert_eq!(rig.session.sound().id, "clarinet");
    assert_eq!(rig.session.snapshot().setup.controller, config, "glide is * there");
    rig.session.use_preset(&whole).unwrap();
    let setup = rig.session.snapshot().setup;
    assert_eq!((setup.controller.glide_mode, setup.controller.breath_max), (GlideMode::Always, 120));
    assert!(rig.session.use_preset("kazoo").is_err());
    rig.run(10);
    assert!(rig.outcomes.iter().any(|o| matches!(o, Outcome::PersistPresets(_))));
}

#[test]
fn a_preset_waits_whole_for_the_player_to_rest() {
    let mut rig = Rig::new("clarinet");
    rig.session.set_switch_at_rest(true);
    rig.play(60);
    rig.run(50);
    // The starter with a flute in the studio.
    rig.session.use_preset("preset-3").unwrap();
    let before = rig.session.snapshot().setup.fx;
    rig.run(50);
    assert!(rig.session.snapshot().pending);
    assert_eq!(rig.session.snapshot().setup.fx, before, "the old sound keeps its effects");
    assert_eq!(rig.session.preset_view()["changed"], false);
    rig.midi(0x80, 60, 0);
    rig.midi(0xb0, 2, 0);
    rig.run(1500);
    let now = rig.session.snapshot();
    assert_eq!((now.pending, now.setup.fx == before), (false, false));
    // Given up, it changes nothing.
    rig.play(60);
    rig.run(50);
    rig.session.use_preset("preset-5").unwrap();
    rig.session.cancel_switch().unwrap();
    rig.run(50);
    assert_eq!((rig.session.sound().id.as_str(), rig.session.snapshot().setup.fx), ("flute", now.setup.fx));
    assert!(rig.session.preset_view()["id"].is_null());
}

#[test]
fn the_player_reaches_presets_by_midi() {
    let mut rig = Rig::new("clarinet");
    let presets = rig.session.presets();
    presets.lock().unwrap().learn(Some("preset-3")).unwrap();
    rig.play(60);
    rig.midi(0xb0, 80, 127);
    rig.run(20);
    assert!(rig.outcomes.contains(&Outcome::Notice("CC 80 is now for \"Concert flute\"".into())));
    assert_eq!(rig.session.sound().id, "clarinet");
    rig.midi(0xb0, 80, 0);
    rig.midi(0xb0, 80, 127);
    rig.run(20);
    assert_eq!(rig.session.sound().id, "flute");
    let row = rig.session.monitor().iter().find(|r| r.input == "CC 80").unwrap().clone();
    assert_eq!((row.used, row.route.as_str()), (true, "a preset"));
    // A pedal that plays no part.
    presets.lock().unwrap().set_step(true, &serde_json::json!({ "type": "program", "number": 7 })).unwrap();
    rig.session.press_button(0xc0 | 7 << 8);
    assert_eq!(rig.session.sound().id, "synth:dw-cinema-brass");
}

#[test]
fn a_preset_without_a_sound_leaves_the_waiting_one_its_other_settings() {
    let mut rig = Rig::new("clarinet");
    rig.session.set_switch_at_rest(true);
    rig.play(60);
    rig.run(50);
    rig.session.use_preset("preset-2").unwrap();
    // Glide always, now.
    rig.session.use_preset("preset-7").unwrap();
    rig.session.switch_now().unwrap();
    rig.run(50);
    let setup = rig.session.snapshot().setup;
    assert_eq!(
        (rig.session.sound().id.as_str(), setup.controller.glide_mode),
        ("hybrid:dw-midnight-sax", GlideMode::Always)
    );
    assert_eq!(setup.fx.preset().unwrap().name, "Jazz club");
}
