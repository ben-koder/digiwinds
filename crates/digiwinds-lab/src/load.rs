//! `load`: how long sounds take to render, period by period, on this machine, and how loud parts
//! add up. The stages play what a busy wind controller sends, as `dw-sound`'s callback runs them.
//!
//! Rendering is deterministic, the computer is not: a clock change or another program slows down
//! different periods each time. Unless paced, a setup is therefore played three times, and
//! `codePercent` is the dearest period in its best pass: what the sound itself needs at worst.
//!
//! It measures the work alone. A real stream adds the driver, the scheduler and other programs,
//! and the hardware denormal flushing that this program does not switch on.

use std::time::{Duration, Instant};

use digiwinds_app::library::{Library, Sound};
use digiwinds_app::session::{Session, Setup};
use digiwinds_app::stage::{output_limiter, Stage, LIMIT_KNEE};
use digiwinds_core::synth::{FxMode, FxParams};
use serde_json::{json, Value};

/// Part of the period that 99.9 % of the callbacks may take.
const ADMIT: f64 = 0.5;
/// Passes when not paced.
const PASSES: usize = 3;
/// Controllers send breath and bend about this often.
const MESSAGE_S: f64 = 0.005;
const NOTE_S: f64 = 0.14;
/// A phrase, with a rest at its end so that attacks and tails are played too.
const PHRASE_S: f64 = 4.0;
const REST_S: f64 = 0.6;
/// With `busy`: how often a sound changes.
const SWITCH_S: f64 = 1.0;
/// Steps of a tune that leaps as well as slurs, in semitones from the reference note.
const TUNE: [i32; 12] = [0, 2, 4, 7, 12, 11, 7, 5, -5, -3, 9, 1];

pub struct Options {
    pub rate: u32,
    pub frames: usize,
    pub seconds: f64,
    /// Waits for each period to begin, as a stream does. Slower, and closer to the truth: caches
    /// cool down and the processor may clock down.
    pub paced: bool,
    /// Records a take and changes sounds while playing.
    pub busy: bool,
    /// Adds the shared effects, all of them.
    pub effects: bool,
}

struct Player {
    session: Session,
    stage: Stage,
    sounds: [Sound; 2],
    offset_s: f64,
    /// Messages played so far.
    sent: u64,
    note: Option<u8>,
    switches: u32,
    peak: f32,
    left: Vec<f32>,
    right: Vec<f32>,
}

impl Player {
    fn new(library: &Library, sound: &Sound, next: &Sound, offset_s: f64, o: &Options) -> Result<Self, String> {
        let mut library = library.clone();
        // A sound from a file is not in the library yet.
        for s in [sound, next] {
            if library.find(&s.id).is_none() {
                library.add(s.clone());
            }
        }
        let (mut session, stage, _) = Session::new(library, Setup::default(), o.rate as f32);
        session.select(Some(sound.engine()), Some(&sound.instrument), None)?;
        if o.effects {
            let all = FxParams { mode: FxMode::Custom, chorus_on: true, ..FxParams::default() };
            session.set_fx(FxParams { delay_level: 60, room_mix: 60, drive: 40, delay_ping_pong: 60, ..all })?;
        }
        if o.busy {
            session.start_recording(0)?;
        }
        Ok(Self {
            session,
            stage,
            sounds: [sound.clone(), next.clone()],
            offset_s,
            sent: 0,
            note: None,
            switches: 0,
            peak: 0.0,
            left: vec![0.0; o.frames],
            right: vec![0.0; o.frames],
        })
    }

    /// What other threads do between callbacks; not timed.
    fn between(&mut self, now_s: f64, busy: bool) -> Result<(), String> {
        self.session.tick();
        if busy && now_s > f64::from(self.switches + 1) * SWITCH_S {
            self.switches += 1;
            let sound = &self.sounds[self.switches as usize % 2];
            self.session.select(Some(sound.engine()), Some(&sound.instrument), None)?;
        }
        Ok(())
    }

    /// The messages due before `end_s`, and the period's audio.
    fn callback(&mut self, end_s: f64) {
        self.stage.begin_callback();
        while self.sent as f64 * MESSAGE_S < end_s {
            let at = self.sent as f64 * MESSAGE_S;
            self.play(at);
            self.sent += 1;
        }
        self.stage.render(&mut self.left, &mut self.right);
        let volume = self.stage.volume();
        self.left.iter_mut().chain(&mut self.right).for_each(|s| *s *= volume);
    }

    fn play(&mut self, at: f64) {
        let t = (at + self.offset_s) % PHRASE_S;
        let at_us = Some((at * 1e6) as u64);
        let send = |stage: &mut Stage, status: u8, d1: u8, d2: u8| {
            stage.midi(u32::from(status) | u32::from(d1) << 8 | u32::from(d2) << 16, at_us);
        };
        let playing = PHRASE_S - REST_S;
        if t >= playing {
            send(&mut self.stage, 0xb0, 2, 0);
            if let Some(old) = self.note.take() {
                send(&mut self.stage, 0x80, old, 0);
            }
            return;
        }
        let swell = (t / playing * std::f64::consts::PI).sin();
        send(&mut self.stage, 0xb0, 2, (30.0 + 97.0 * swell) as u8);
        let bend = 8192.0 + 900.0 * (t * 2.0 * std::f64::consts::PI * 5.5).sin();
        send(&mut self.stage, 0xe0, (bend as u16 & 0x7f) as u8, (bend as u16 >> 7) as u8);
        let step = TUNE[(t / NOTE_S) as usize % TUNE.len()];
        let sound = &self.sounds[self.switches as usize % 2];
        let note = (i32::from(sound.ref_note) + step).clamp(0, 127) as u8;
        if self.note != Some(note) {
            send(&mut self.stage, 0x90, note, 90);
            if let Some(old) = self.note.replace(note) {
                send(&mut self.stage, 0x80, old, 0);
            }
        }
    }
}

fn db(x: f32) -> f64 {
    (f64::from(20.0 * x.max(1e-6).log10()) * 10.0).round() / 10.0
}

/// What one pass over the setup measured.
struct Pass {
    /// Nanoseconds of work in each period.
    work: Vec<u32>,
    peaks: Vec<f32>,
    sum_peak: f32,
    limited: u64,
    faults: u32,
}

/// Plays `sounds` together, one per part.
fn pass(library: &Library, sounds: &[&Sound], o: &Options) -> Result<Pass, String> {
    let period = o.frames as f64 / f64::from(o.rate);
    let count = (o.seconds / period).ceil() as usize;
    let mut players = Vec::new();
    for (i, sound) in sounds.iter().enumerate() {
        // What `busy` changes to: the other part's sound, or some sound.
        let next = match sounds.get((i + 1) % sounds.len()) {
            Some(other) if other.id != sound.id => other,
            _ => library.find("waveguide:tenor-sax").map_or(*sound, |s| s.1),
        };
        // Parts out of step, as two people play.
        players.push(Player::new(library, sound, next, i as f64 * 0.37, o)?);
    }
    let mut done = Pass { work: Vec::with_capacity(count), peaks: Vec::new(), sum_peak: 0.0, limited: 0, faults: 0 };
    let mut limiter = output_limiter(o.rate as f32);
    let mut mix = [vec![0.0f32; o.frames], vec![0.0f32; o.frames]];
    let began = Instant::now();
    let mut told = began;
    for i in 0..count {
        for p in &mut players {
            p.between(i as f64 * period, o.busy)?;
        }
        if o.paced {
            let due = began + Duration::from_secs_f64(i as f64 * period);
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
        }
        let started = Instant::now();
        mix.iter_mut().for_each(|c| c.fill(0.0));
        for p in &mut players {
            p.callback((i + 1) as f64 * period);
            for (sum, part) in mix.iter_mut().zip([&p.left, &p.right]) {
                sum.iter_mut().zip(part).for_each(|(s, x)| *s += x);
            }
        }
        for s in mix.iter().flatten() {
            done.sum_peak = done.sum_peak.max(s.abs());
            done.limited += u64::from(s.abs() > LIMIT_KNEE);
        }
        let [left, right] = &mut mix;
        limiter.process(left, right);
        done.work.push(started.elapsed().as_nanos().min(u128::from(u32::MAX)) as u32);
        std::hint::black_box(&mix);
        for p in &mut players {
            p.peak = p.left.iter().chain(&p.right).fold(p.peak, |m, s| m.max(s.abs()));
        }
        if told.elapsed() > Duration::from_secs(10) {
            told = Instant::now();
            eprintln!("  {:.0} of {:.0} s", i as f64 * period, o.seconds);
        }
    }
    done.peaks = players.iter().map(|p| p.peak).collect();
    done.faults = players.iter().map(|p| p.stage.renderer().faults()).sum();
    Ok(done)
}

fn run(library: &Library, sounds: &[&Sound], o: &Options) -> Result<Value, String> {
    let passes = if o.paced { 1 } else { PASSES };
    let passes: Vec<Pass> = (0..passes).map(|_| pass(library, sounds, o)).collect::<Result<_, _>>()?;
    let first = &passes[0];
    let count = first.work.len();
    let code = (0..count).filter_map(|i| passes.iter().map(|p| p.work[i]).min()).max().unwrap_or(0);
    let mut work: Vec<u32> = passes.iter().flat_map(|p| p.work.iter().copied()).collect();
    work.sort_unstable();
    let period_ns = o.frames as f64 / f64::from(o.rate) * 1e9;
    let share = |ns: u32| f64::from(ns) / period_ns;
    let at = |q: f64| share(work[((work.len() - 1) as f64 * q) as usize]);
    let percent = |x: f64| (x * 1000.0).round() / 10.0;
    let p999 = at(0.999);
    let misses = work.iter().filter(|&&ns| share(ns) > 1.0).count();
    let mut report = json!({
        "sounds": sounds.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        "medianPercent": percent(at(0.5)),
        "p999Percent": percent(p999),
        "maxPercent": percent(at(1.0)),
        "missedDeadlines": misses,
        "admitted": p999 < ADMIT && misses == 0,
        "peakDbfs": first.peaks.iter().map(|p| db(*p)).collect::<Vec<_>>(),
        "faults": first.faults,
    });
    if !o.paced {
        report["codePercent"] = percent(share(code)).into();
    }
    report["limitedPercent"] = percent(first.limited as f64 / (count * o.frames * 2) as f64).into();
    if sounds.len() > 1 {
        report["sumPeakDbfs"] = db(first.sum_peak).into();
    }
    Ok(report)
}

/// Each of `setups` (one or two sounds that play together). Without any: every sound alone, then
/// the costliest two and the loudest two together.
pub fn load(library: &Library, setups: &[Vec<Sound>], o: &Options) -> Result<Value, String> {
    let mut runs = Vec::new();
    for setup in setups {
        eprintln!("{}", setup.iter().map(|s| s.id.as_str()).collect::<Vec<_>>().join(" + "));
        runs.push(run(library, &setup.iter().collect::<Vec<_>>(), o)?);
    }
    if setups.is_empty() {
        let all: Vec<&Sound> = library.iter().collect();
        for sound in &all {
            runs.push(run(library, &[sound], o)?);
        }
        let mut pair = |of: &dyn Fn(&Value) -> f64| {
            let mut order: Vec<usize> = (0..all.len()).collect();
            order.sort_by(|&a, &b| of(&runs[b]).total_cmp(&of(&runs[a])));
            let both = run(library, &[all[order[0]], all[order[1]]], o)?;
            runs.push(both);
            Ok::<(), String>(())
        };
        pair(&|r| r["medianPercent"].as_f64().unwrap_or(0.0))?;
        pair(&|r| r["peakDbfs"][0].as_f64().unwrap_or(-200.0))?;
    }
    let admitted = runs.iter().filter(|r| r["admitted"] == true).count();
    Ok(json!({
        "sampleRate": o.rate,
        "frames": o.frames,
        "periodMs": (o.frames as f64 / f64::from(o.rate) * 1e5).round() / 100.0,
        "secondsEach": o.seconds,
        "paced": o.paced,
        "busy": o.busy,
        "effects": o.effects,
        "admitted": admitted,
        "of": runs.len(),
        "runs": runs,
    }))
}
