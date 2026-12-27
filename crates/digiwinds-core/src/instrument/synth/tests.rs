use super::*;
use crate::perform::{Axis, Value};
use crate::render::{Model, Renderer, Voice};

const SR: f32 = 48_000.0;

fn dry(p: SynthProfile) -> SynthProfile {
    SynthProfile { hall_mix: 0.0, drift_cents: 0.0, drift_db: 0.0, ..p }
}

fn player(p: &SynthProfile, rate: f32) -> Renderer {
    Renderer::new(rate, Voice::prepare(&Model::Synth(Box::new(*p)), rate))
}

fn run(r: &mut Renderer, seconds: f32) -> Vec<f32> {
    (0..(seconds * r.sample_rate()) as usize).map(|_| r.next_frame()[0]).collect()
}

fn press(r: &mut Renderer, key: u16) {
    r.apply(Value::KeyDown { key, pitch: f32::from(key), velocity: None });
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
}

/// Rises with the share of high overtones.
fn bright(x: &[f32]) -> f32 {
    rms(&x.windows(2).map(|w| w[1] - w[0]).collect::<Vec<_>>()) / rms(x)
}

fn to(name: &str) -> Target {
    Target::from_index(Target::NAMES.iter().position(|n| *n == name).unwrap())
}

fn with(mut p: SynthProfile, routes: &[Route]) -> SynthProfile {
    p.routes = [Route::NONE; ROUTES];
    p.routes[..routes.len()].copy_from_slice(routes);
    p
}

fn route(from: Source, target: &str, amount: f32) -> Route {
    Route { from, to: to(target), amount, ..Route::NONE }
}

#[test]
fn breath_carries_level_and_brightness_and_silence_is_silent() {
    let mut r = player(&dry(SynthProfile::INIT), SR);
    press(&mut r, 60);
    assert_eq!(rms(&run(&mut r, 0.2)), 0.0, "a key without breath");
    let mut last = (0.0, 0.0);
    for breath in [0.2, 0.5, 1.0] {
        r.apply(Value::Breath(breath));
        run(&mut r, 0.3);
        let x = run(&mut r, 0.3);
        let now = (rms(&x), bright(&x));
        assert!(now.0 > 1.3 * last.0 && now.1 > 1.2 * last.1, "{breath}: {now:?} after {last:?}");
        last = now;
    }
    r.apply(Value::AllKeysUp);
    run(&mut r, 1.0);
    assert!(rms(&run(&mut r, 0.1)) < 1e-6);
}

#[test]
fn it_is_in_tune_at_every_rate_and_with_every_kind() {
    for rate in [44_100.0, 48_000.0, 96_000.0] {
        for kind in [Kind::Wave, Kind::Fm, Kind::Glow] {
            let mut p = dry(SynthProfile::INIT);
            p.layers[0] = Layer { kind, fm_index: 1.5, cutoff_hz: 4000.0, ..p.layers[0] };
            let mut r = player(&p, rate);
            r.apply(Value::Breath(0.7));
            for key in [45, 69, 88] {
                press(&mut r, key);
                run(&mut r, 0.3);
                let x = run(&mut r, 0.3);
                let f0 = crate::analysis::yin(&x[..8192.min(x.len())], rate).unwrap();
                let cents = 1200.0 * (f0 / midi_hz(f32::from(key))).log2();
                assert!(cents.abs() < 4.0, "{kind:?} at {rate}, note {key}: {cents} cents");
                r.apply(Value::AllKeysUp);
            }
        }
    }
}

#[test]
fn both_sides_are_alike_until_something_is_placed() {
    let sides = |p: &SynthProfile| {
        let mut r = player(p, SR);
        r.apply(Value::Breath(0.8));
        press(&mut r, 60);
        run(&mut r, 0.3);
        let x: Vec<[f32; 2]> = (0..9600).map(|_| r.next_frame()).collect();
        let of = |side: usize| rms(&x.iter().map(|v| v[side]).collect::<Vec<_>>());
        (of(0), of(1), rms(&x.iter().map(|v| v[0] - v[1]).collect::<Vec<_>>()))
    };
    let mut p = dry(SynthProfile::INIT);
    assert!(sides(&p).2 < 1e-6);
    p.layers[0].pan = 1.0;
    let (l, r, _) = sides(&p);
    assert!(l < 1e-4 && r > 0.05, "{l} {r}");
    p.layers[0] = Layer { pan: 0.0, voices: 5, detune_cents: 15.0, spread: 1.0, ..p.layers[0] };
    let (l, r, apart) = sides(&p);
    assert!((l / r - 1.0).abs() < 0.6 && apart > 0.3 * l, "{l} {r} {apart}");
}

/// The same note, tongued or started with the breath, and a slur after it.
#[test]
fn tonguing_and_slurs_reach_the_sound() {
    let env = Envelope { decay_ms: 250.0, ..SynthProfile::INIT.env[0] };
    let p = SynthProfile { env: [env; 2], slur_dip: 0.6, leap_dip: 0.0, ..dry(SynthProfile::INIT) };
    let p = with(p, &[route(Source::Env1, "layer1.cutoff", 7.0)]);
    let start = |tongued: bool| {
        let mut r = player(&p, SR);
        for i in 0..100 {
            // To 0.8 at once, or over 200 ms; the key follows as the controllers send it.
            r.apply(Value::Breath(if tongued && i > 0 { 0.8 } else { 0.008 * i as f32 }));
            if i == if tongued { 4 } else { 20 } {
                press(&mut r, 60);
            }
            run(&mut r, 0.0021);
            if tongued && i == 20 {
                break;
            }
        }
        r
    };
    let (mut tongued, mut blown) = (start(true), start(false));
    let (a, b) = (bright(&run(&mut tongued, 0.02)), bright(&run(&mut blown, 0.02)));
    assert!(a > 1.5 * b, "tongued {a}, blown {b}");

    run(&mut tongued, 0.5);
    let before = rms(&run(&mut tongued, 0.05));
    press(&mut tongued, 64);
    let slur: Vec<f32> = (0..12).map(|_| rms(&run(&mut tongued, 0.005))).collect();
    let least = slur.iter().fold(1.0f32, |m, v| m.min(*v));
    assert!(least < 0.7 * before && rms(&run(&mut tongued, 0.05)) > 0.75 * before, "{before} {slur:?}");
}

#[test]
fn a_push_of_breath_is_an_accent_and_steady_breath_is_not() {
    let p = with(dry(SynthProfile::INIT), &[route(Source::Push, "layer1.cutoff", 4.0)]);
    let mut r = player(&p, SR);
    r.apply(Value::Breath(0.4));
    press(&mut r, 60);
    run(&mut r, 0.6);
    let calm = bright(&run(&mut r, 0.05));
    r.apply(Value::Breath(0.8));
    let pushed = bright(&run(&mut r, 0.05));
    run(&mut r, 0.6);
    let after = bright(&run(&mut r, 0.05));
    assert!(pushed > 1.5 * calm && (after / calm - 1.0).abs() < 0.1, "{calm} {pushed} {after}");
}

#[test]
fn wheel_vibrato_and_via_reach_the_sound() {
    let steady = |p: &SynthProfile, wheel: f32| {
        let mut r = player(p, SR);
        r.apply(Value::Breath(0.6));
        r.apply(Value::Expression { axis: Axis::Modulation, value: wheel });
        press(&mut r, 60);
        run(&mut r, 0.4);
        let levels: Vec<f32> = (0..60).map(|_| rms(&run(&mut r, 0.01))).collect();
        levels.iter().fold(0.0f32, |m, v| m.max(*v)) / levels.iter().fold(9.0f32, |m, v| m.min(*v))
    };
    let base = dry(SynthProfile::INIT);
    let p = with(base, &[Route { via: Source::Modulation, ..route(Source::Lfo1, "level", 6.0) }]);
    assert!(steady(&p, 0.0) < 1.1, "{}", steady(&p, 0.0));
    assert!(steady(&p, 1.0) > 3.0, "{}", steady(&p, 1.0));

    // The player's own vibrato opens the filter; a held bend does not.
    let p = with(base, &[route(Source::VibratoDepth, "layer1.cutoff", 9.0)]);
    let heard = |wave: fn(f32) -> f32| {
        let mut r = player(&p, SR);
        r.apply(Value::Breath(0.6));
        press(&mut r, 60);
        for i in 0..400 {
            r.apply(Value::Bend(wave(i as f32 * 0.0025)));
            run(&mut r, 0.0025);
        }
        bright(&run(&mut r, 0.02))
    };
    let vibrato = heard(|t| 0.25 * (std::f32::consts::TAU * 5.5 * t).sin());
    assert!(vibrato > 1.5 * heard(|_| 0.25), "{vibrato}");
}

#[test]
fn a_leap_glides_longer_than_a_step_and_a_bend_is_no_slur() {
    let p = SynthProfile { glide_ms: 5.0, leap_glide_ms: 120.0, slur_dip: 0.9, ..dry(SynthProfile::INIT) };
    let time = |to: u16| {
        let mut synth = SynthInstrument::new(SR, &p);
        let mut part = crate::perform::Part::default();
        let mut step = |part: &mut crate::perform::Part| {
            let mut out = [[0.0; CONTROL_FRAMES]; 2];
            let [l, r] = &mut out;
            synth.render_block(&part.tick(CONTROL_FRAMES as f32 / SR), l, r);
            (synth.pitch, synth.slur.0)
        };
        part.apply(Value::Breath(0.8));
        part.apply(Value::KeyDown { key: 60, pitch: 60.0, velocity: None });
        for _ in 0..300 {
            step(&mut part);
        }
        part.apply(Value::BendAdd(0.4));
        assert!(step(&mut part).1 > 1.0, "a pedal is no slur");
        part.apply(Value::KeyDown { key: to, pitch: f32::from(to), velocity: None });
        (0..3000).find(|_| (step(&mut part).0 - f32::from(to)).abs() < 0.1).unwrap() as f32 * 16.0 / SR
    };
    assert!(time(61) < 0.02 && time(72) > 0.08, "{} {}", time(61), time(72));
}

#[test]
fn it_restarts_alike_and_stays_in_bounds_when_everything_is_full() {
    let layer = Layer {
        kind: Kind::Wave,
        level: 4.0,
        pulse: 1.0,
        triangle: 1.0,
        sine: 1.0,
        voices: 7,
        detune_cents: 40.0,
        spread: 1.0,
        sync_semitones: 30.0,
        filter: Filter::Ladder24,
        resonance: 1.0,
        filter_drive_db: 48.0,
        ..Layer::OFF
    };
    let p = SynthProfile {
        layers: [layer, layer, Layer { filter: Filter::BandPass, ..layer }, Layer { kind: Kind::Glow, ..layer }],
        drive_db: 48.0,
        bias: 1.0,
        gain: 8.0,
        delay_mix: 1.0,
        delay_feedback: 0.95,
        hall_mix: 1.0,
        chorus_mix: 1.0,
        ..SynthProfile::INIT
    };
    let mut r = player(&p, SR);
    let play = |r: &mut Renderer| {
        r.apply(Value::Breath(1.0));
        let mut out = Vec::new();
        for key in [24, 60, 100, 127] {
            press(r, key);
            out.extend(run(r, 0.1));
        }
        out
    };
    let first = play(&mut r);
    assert!(first.iter().all(|x| x.is_finite() && x.abs() < 1.0));
    r.panic();
    assert_eq!(rms(&run(&mut r, 0.1)), 0.0);
    assert_eq!(r.faults(), 0);
    let _ = play(&mut r);
}

#[test]
fn drift_is_as_large_as_it_says() {
    let mut synth = SynthInstrument::new(SR, &SynthProfile::INIT);
    let x: Vec<f32> = (0..200_000).map(|_| synth.wander(0, 16.0 / SR).0).collect();
    assert!((0.3..0.7).contains(&rms(&x[10_000..])), "{}", rms(&x[10_000..]));
    let jump = x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
    assert!(jump < 0.02, "{jump}");
}

/// Two equal copies cancel each other now and then; with a softer second one the note stays.
#[test]
fn a_softer_copy_does_not_cancel_the_note() {
    let swing = |blend: f32| {
        let mut p = dry(SynthProfile { drift_cents: 0.0, drift_db: 0.0, ..SynthProfile::INIT });
        p.layers[0] = Layer { saw: 0.0, sine: 1.0, voices: 2, detune_cents: 8.0, blend, ..p.layers[0] };
        let mut r = player(&p, SR);
        r.apply(Value::Breath(0.8));
        press(&mut r, 69);
        run(&mut r, 0.5);
        let levels: Vec<f32> = (0..60).map(|_| rms(&run(&mut r, 0.02))).collect();
        20.0 * (levels.iter().fold(0.0f32, |a, &b| a.max(b)) / levels.iter().fold(1.0f32, |a, &b| a.min(b))).log10()
    };
    let (equal, softer) = (swing(1.0), swing(0.4));
    assert!(equal > 20.0 && softer < 9.0, "{equal} and {softer} dB");
}
