//! Compare attacks of recordings and engines: rise time, accent, click, and onset brightness.
//!
//! ```text
//! cargo run --release -p digiwinds-core --example onsets -- rec <files…>
//! cargo run --release -p digiwinds-core --example onsets -- model <selection…> [--gesture tongue|accent[:share]|breath:<ms>] [--step n]
//! cargo run --release -p digiwinds-core --example onsets -- fit <selection> [evaluations]
//! cargo run --release -p digiwinds-core --example onsets -- slurs <selection…>
//! ```
//!
//! `fitslurs <waveguide:instrument>` fits the key-change losses to the recorded dips.
//! `slurs` plays EWI slurs (new note-on, old note-off 3 ms later) over the range and compares
//! the median glide (10 → 90 % pitch time) and level dip of steps, leaps, and octaves with the
//! recordings (Philharmonia legato phrases).
//!
//! `fit` matches the model's attacks to measured references (`targets`): Iowa MIS notes for a
//! normal tongue (the EWI's breath step), the longest Philharmonia notes for an accent (a step
//! overshooting by 20 %).
//! It prints the fitted attack fields to paste into the profile.
//!
//! Recordings are grouped by the dynamic in their file name. Models are played as an EWI sends
//! breath (`analysis::onset::Gesture`, measured on real takes: a tongued attack is a step) at
//! breath 40/80/120, over their range. See `analysis::onset` for the measures. Medians are printed.
use digiwinds_core::analysis::fit::nelder_mead;
use digiwinds_core::analysis::note::analyze_notes;
use digiwinds_core::analysis::onset::{analyze_onset, play_like_ewi, Gesture, Onset};
use digiwinds_core::analysis::phrase::slur_reference;
use digiwinds_core::analysis::{instrument_slur, load_file, median};
use digiwinds_core::instrument::{
    parse_selection, profile_by_id, wg_profile_by_id, Profile, SpectralInstrument, WaveguideInstrument, WgProfile,
};
use digiwinds_core::render::Model;
use digiwinds_core::{EngineKind, Instrument, Rig};

const SR: f32 = 48_000.0;
const MAX_HZ: f32 = 12_000.0;
const BREATHS: [(f32, &str); 3] = [(40.0, "pp"), (80.0, "mf"), (120.0, "ff")];
const DYNAMICS: [(&str, &str); 9] = [
    ("pianissimo", "pp"),
    ("piano", "p"),
    ("mezzo-piano", "mp"),
    ("mezzo-forte", "mf"),
    ("fortissimo", "ff"),
    ("forte", "f"),
    (".pp.", "pp"),
    (".mf.", "mf"),
    (".ff.", "ff"),
];

fn summary(label: &str, onsets: &[Onset]) {
    if onsets.is_empty() {
        return;
    }
    let m = |f: fn(&Onset) -> f32| median(onsets.iter().map(f));
    println!(
        "{label:<6} {:>4}  rise {:>5.1} ms  overshoot {:>+5.1} dB  click {:>+6.1} dB  bright {:>+5.1} dB  surge {:>+5.1} dB",
        onsets.len(),
        m(|o| o.rise_ms),
        m(|o| o.overshoot_db),
        m(|o| o.click_db),
        m(|o| o.bright_db),
        m(|o| o.surge_db)
    );
}

fn recordings(files: &[String]) {
    let mut groups: Vec<(&str, Vec<Onset>)> = Vec::new();
    for file in files {
        let audio = match load_file(file) {
            Ok(a) => a,
            Err(e) => {
                eprintln!("{e}");
                continue;
            }
        };
        let name = file.rsplit('/').next().unwrap_or(file).to_lowercase();
        let dynamic = DYNAMICS.iter().find(|(k, _)| name.contains(k)).map_or("?", |(_, d)| d);
        let found: Vec<Onset> = analyze_notes(&audio.samples, audio.sample_rate, MAX_HZ)
            .iter()
            .filter_map(|n| analyze_onset(&audio.samples, audio.sample_rate, n))
            .collect();
        match groups.iter_mut().find(|(d, _)| *d == dynamic) {
            Some((_, v)) => v.extend(found),
            None => groups.push((dynamic, found)),
        }
    }
    for order in ["pp", "p", "mp", "mf", "f", "ff", "?"] {
        if let Some((_, v)) = groups.iter().find(|(d, _)| *d == order) {
            summary(order, v);
        }
    }
}

/// `WG_SET="field=value,…"`: experiment with waveguide fields without editing the profile.
fn wg_overrides(p: &mut WgProfile) {
    let Ok(spec) = std::env::var("WG_SET") else { return };
    for item in spec.split(',').filter(|s| !s.is_empty()) {
        let Some((k, v)) = item.split_once('=') else { continue };
        let Ok(v) = v.parse::<f32>() else { continue };
        if let Err(e) = p.set_field(k, v) {
            eprintln!("WG_SET: {e}");
        }
    }
}

fn model(id: &str, gesture: Gesture, step: usize) -> Result<(), String> {
    let (engine, instrument) = parse_selection(id).ok_or_else(|| format!("unknown {id}"))?;
    let instrument = instrument.ok_or_else(|| format!("{id} names no instrument"))?;
    let (low, high) = match engine {
        Some(EngineKind::Waveguide) => wg_profile_by_id(instrument).map(|p| (p.low_note, p.high_note)),
        _ => profile_by_id(instrument).map(|p| (p.ref_note as u8 - 10, p.ref_note as u8 + 14)),
    }
    .ok_or("no profile")?;
    println!("{id} ({gesture:?})");
    for (breath, label) in BREATHS {
        let mut onsets = Vec::new();
        let mut wrong = Vec::new();
        for note in (low..=high).step_by(step) {
            let mut rig = Rig::new(SR);
            rig.select_id(id);
            if let Model::Waveguide(mut p) = rig.model() {
                wg_overrides(&mut p);
                rig.override_model(Model::Waveguide(p));
            }
            let buf = play_like_ewi(&mut rig, SR, note, breath, gesture, 0.8);
            let notes = analyze_notes(&buf, SR, MAX_HZ);
            if let Some(n) = notes.iter().max_by_key(|n| n.end - n.start) {
                onsets.extend(analyze_onset(&buf, SR, n));
                if (n.pitch - note as f32).abs() > 0.5 {
                    wrong.push(format!("{note}→{:.0}", n.pitch));
                }
            }
        }
        summary(label, &onsets);
        if !wrong.is_empty() {
            println!("       wrong regime: {}", wrong.join(" "));
        }
    }
    Ok(())
}

/// A measured reference: the attack at `breath` played with `gesture`.
struct Target {
    breath: f32,
    gesture: Gesture,
    rise_ms: f32,
    overshoot_db: f32,
    click_db: f32,
    bright_db: f32,
}

const fn t(breath: f32, gesture: Gesture, rise_ms: f32, overshoot_db: f32, click_db: f32, bright_db: f32) -> Target {
    Target { breath, gesture, rise_ms, overshoot_db, click_db, bright_db }
}

/// What a normal tongue and an accent are on the EWI (measured on takes: a step; accents
/// overshoot the level by ~20 % at p90).
const TONGUE: Gesture = Gesture::Tongue;
const ACCENT: Gesture = Gesture::Accent(0.2);

/// Medians from `onsets rec`. Normal tongue: Iowa MIS mf/ff. Accent: Philharmonia
/// 1.5 s notes (their saxophonist articulates very hard; the other players far less), matched
/// to the EWI's pushed accent.
fn targets(instrument: &str) -> Vec<Target> {
    match instrument {
        "alto-sax" | "tenor-sax" => vec![
            // pp: no clean reference (Iowa pp notes swell in); between Philharmonia pp clarinet and flute.
            t(40.0, TONGUE, 60.0, 1.0, -9.0, 0.5),
            t(80.0, TONGUE, 36.0, 2.4, -9.3, 1.1),
            t(120.0, TONGUE, 22.0, 2.5, -1.2, 1.7),
            t(80.0, ACCENT, 6.0, 7.3, 5.5, 1.7),
            t(120.0, ACCENT, 4.0, 7.2, 7.8, 1.3),
        ],
        "clarinet" => vec![
            t(80.0, TONGUE, 54.0, -0.1, -8.1, 0.0),
            t(120.0, TONGUE, 20.0, 3.1, -11.1, 0.0),
            t(120.0, ACCENT, 12.0, 3.4, -4.0, 0.1),
        ],
        "trumpet" => vec![t(120.0, TONGUE, 22.0, 1.5, -3.5, -0.2), t(120.0, ACCENT, 22.0, 1.8, -6.7, -0.6)],
        "french-horn" => vec![
            t(40.0, TONGUE, 20.0, 2.1, 0.9, 0.9),
            t(80.0, TONGUE, 35.9, 3.0, -5.3, 0.0),
            t(120.0, TONGUE, 43.9, 3.0, -13.5, -2.0),
        ],
        "flute" => vec![
            t(80.0, TONGUE, 140.0, -0.5, -7.0, 0.0),
            t(120.0, TONGUE, 110.0, -0.4, -7.4, -0.2),
            t(120.0, ACCENT, 50.0, 2.1, -7.9, 0.1),
        ],
        "oboe" => vec![
            // Iowa mf/pp mostly swell in over 180–400 ms; tongued notes in Iowa + Philharmonia f/ff rise in 20–42 ms.
            t(40.0, TONGUE, 65.0, 1.0, -10.4, 0.0),
            t(80.0, TONGUE, 34.0, 1.0, -3.8, 0.0),
            t(120.0, TONGUE, 25.0, 0.5, -2.8, 0.1),
            t(80.0, ACCENT, 22.0, 2.2, -5.4, -0.2),
            t(120.0, ACCENT, 18.0, 2.2, -1.6, 0.2),
        ],
        "bassoon" => vec![
            t(40.0, TONGUE, 47.9, 2.5, -5.5, 0.1),
            t(80.0, TONGUE, 63.9, 0.7, -7.5, -0.2),
            t(120.0, TONGUE, 22.0, 1.6, -4.8, 0.0),
            t(80.0, ACCENT, 14.0, 2.7, -0.8, 0.5),
            t(120.0, ACCENT, 12.0, 4.9, -0.3, 1.3),
        ],
        _ => vec![],
    }
}

/// Median onset over the range, notes rendered in parallel.
fn measure(
    make: &(dyn Fn() -> Box<dyn Instrument> + Sync),
    notes: &[u8],
    breath: f32,
    gesture: Gesture,
) -> Option<Onset> {
    let found: Vec<Onset> = std::thread::scope(|scope| {
        let handles: Vec<_> = notes
            .iter()
            .map(|&note| {
                scope.spawn(move || {
                    let mut inst = make();
                    let buf = play_like_ewi(inst.as_mut(), SR, note, breath, gesture, 0.8);
                    let notes = analyze_notes(&buf, SR, MAX_HZ);
                    notes.iter().max_by_key(|n| n.end - n.start).and_then(|n| analyze_onset(&buf, SR, n))
                })
            })
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok().flatten()).collect()
    });
    if found.len() * 2 < notes.len() {
        return None;
    }
    let m = |f: fn(&Onset) -> f32| median(found.iter().map(f));
    Some(Onset {
        rise_ms: m(|o| o.rise_ms),
        overshoot_db: m(|o| o.overshoot_db),
        click_db: m(|o| o.click_db),
        bright_db: m(|o| o.bright_db),
        surge_db: m(|o| o.surge_db),
    })
}

/// Rise in log ratio (1.5× ≈ 1), overshoot in 2 dB units; clicks (4 dB) and onset brightness
/// (2 dB) only when they exceed the reference: a cleaner onset than the recording is no fault.
fn cost(make: &(dyn Fn() -> Box<dyn Instrument> + Sync), notes: &[u8], targets: &[Target], show: bool) -> f32 {
    let mut total = 0.0;
    for t in targets {
        let Some(o) = measure(make, notes, t.breath, t.gesture) else {
            total += 100.0;
            continue;
        };
        let c = ((o.rise_ms.max(1.0) / t.rise_ms).ln() / 1.5f32.ln()).powi(2)
            + ((o.overshoot_db - t.overshoot_db) / 2.0).powi(2)
            + ((o.click_db - t.click_db).max(0.0) / 4.0).powi(2)
            + ((o.bright_db - t.bright_db).max(0.0) / 2.0).powi(2);
        if show {
            println!(
                "  breath {:>3} {:<12}: rise {:>5.1}/{:>5.1} ms  over {:>+5.1}/{:>+5.1}  click {:>+6.1}/{:>+6.1}  bright {:>+5.1}/{:>+5.1}  (model/target)",
                t.breath, format!("{:?}", t.gesture), o.rise_ms, t.rise_ms, o.overshoot_db, t.overshoot_db, o.click_db, t.click_db, o.bright_db, t.bright_db
            );
        }
        // Normal tonguing is most of playing; accents count half.
        total += if t.gesture == TONGUE { 2.0 * c } else { c };
    }
    total
}

/// A fitted field: range, log scale, accessors.
struct Param<P> {
    name: &'static str,
    lo: f32,
    hi: f32,
    log: bool,
    get: fn(&P) -> f32,
    set: fn(&mut P, f32),
}

macro_rules! param {
    ($ty:ty, $name:ident, $lo:expr, $hi:expr, $log:expr) => {
        Param::<$ty> { name: stringify!($name), lo: $lo, hi: $hi, log: $log, get: |p| p.$name, set: |p, v| p.$name = v }
    };
}

fn unit<P>(p: &Param<P>, x: f32) -> f32 {
    let (lo, hi, x) = if p.log { (p.lo.ln(), p.hi.ln(), x.max(p.lo).ln()) } else { (p.lo, p.hi, x) };
    ((x - lo) / (hi - lo)).clamp(0.0, 1.0)
}

fn value<P>(p: &Param<P>, u: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    if p.log {
        (p.lo.ln() + u * (p.hi.ln() - p.lo.ln())).exp()
    } else {
        p.lo + u * (p.hi - p.lo)
    }
}

fn fit_generic<P: Copy + Sync>(
    start: P,
    params: &[Param<P>],
    make: fn(&P) -> Box<dyn Instrument>,
    notes: &[u8],
    targets: &[Target],
    budget: usize,
) {
    let apply = |u: &[f32]| {
        let mut p = start;
        for (param, &x) in params.iter().zip(u) {
            (param.set)(&mut p, value(param, x));
        }
        p
    };
    let x0: Vec<f32> = params.iter().map(|p| unit(p, (p.get)(&start))).collect();
    println!("before:");
    let before = cost(&|| make(&start), notes, targets, true);
    let f = |u: &[f32]| {
        let p = apply(u);
        cost(&|| make(&p), notes, targets, false)
    };
    let (best, used) = nelder_mead(&f, &x0, 0.15, budget);
    let fitted = apply(&best);
    println!("after ({used} evaluations):");
    let after = cost(&|| make(&fitted), notes, targets, true);
    println!("cost {before:.2} -> {after:.2}");
    for p in params {
        println!("    {}: {:.3},", p.name, (p.get)(&fitted));
    }
}

fn fit(id: &str, budget: usize) -> Result<(), String> {
    let (engine, instrument) = parse_selection(id).ok_or_else(|| format!("unknown {id}"))?;
    let instrument = instrument.ok_or("name an instrument")?;
    let targets = targets(instrument);
    if targets.is_empty() {
        return Err(format!("no attack references for {instrument}"));
    }
    if engine == Some(EngineKind::Waveguide) {
        let p = *wg_profile_by_id(instrument).ok_or("no waveguide profile")?;
        let p = WgProfile { jitter_cents: 0.0, jitter_pressure: 0.0, ..p };
        let notes: Vec<u8> = (p.low_note..=p.high_note).step_by(5).collect();
        let params = [
            param!(WgProfile, tongue_ms, 0.5, 40.0, true),
            param!(WgProfile, accent, 0.0, 0.6, false),
            param!(WgProfile, accent_ms, 5.0, 150.0, true),
            param!(WgProfile, tongue_noise, 0.0, 6.0, false),
        ];
        fit_generic(p, &params, |p| Box::new(WaveguideInstrument::new(SR, p)), &notes, &targets, budget);
    } else {
        let p = *profile_by_id(instrument).ok_or("no profile")?;
        let p = Profile { jitter_cents: 0.0, jitter_db: 0.0, ..p };
        // Up to the top register: high notes speak fastest and are where a too-short build-up clicks.
        let notes: Vec<u8> = (p.ref_note as u8 - 10..=p.ref_note as u8 + 22).step_by(4).collect();
        let params = [
            param!(Profile, attack_ms, 0.3, 80.0, true),
            param!(Profile, attack_drive_exp, 0.0, 3.0, false),
            param!(Profile, accent_db, 0.0, 10.0, false),
            param!(Profile, accent_ms, 5.0, 150.0, true),
            param!(Profile, accent_soft, 0.0, 1.0, false),
            param!(Profile, tongue_noise, 0.0, 3.0, false),
            param!(Profile, tongue_breath_exp, 0.0, 4.0, false),
            param!(Profile, blip, 0.0, 0.5, false),
        ];
        fit_generic(p, &params, |p| Box::new(SpectralInstrument::new(SR, p)), &notes, &targets, budget);
    }
    Ok(())
}

const SLUR_CLASSES: [(&str, &[i16]); 3] =
    [("steps", &[1, -1, 2, -2]), ("leaps", &[4, -5, 7, -7, 9]), ("octaves", &[12, -12])];

/// Waveguide slur-loss overrides: (key_loss, leap_loss, octave_loss, leap_ms).
type SlurParams = [Option<f32>; 4];

/// Median glide, median dip, and the share of slurs that stayed connected, for one class.
fn slur_stats(id: &str, class: usize, step: usize, params: SlurParams) -> Result<(f32, f32, f32, usize), String> {
    let (engine, instrument) = parse_selection(id).ok_or_else(|| format!("unknown {id}"))?;
    let instrument = instrument.ok_or("name an instrument")?;
    let (low, high) = match engine {
        Some(EngineKind::Waveguide) => wg_profile_by_id(instrument).map(|p| (p.low_note, p.high_note)),
        _ => profile_by_id(instrument).map(|p| (p.ref_note as u8 - 10, p.ref_note as u8 + 14)),
    }
    .ok_or("no profile")?;
    let intervals = SLUR_CLASSES[class].1;
    let jobs: Vec<(u8, u8)> = (low..=high)
        .step_by(step)
        .flat_map(|from| intervals.iter().map(move |&i| (from, (from as i16 + i) as u8)))
        .filter(|&(_, to)| (low..=high).contains(&to))
        .collect();
    let found: Vec<(f32, f32, bool)> = std::thread::scope(|scope| {
        let handles: Vec<_> = jobs
            .iter()
            .map(|&(from, to)| {
                scope.spawn(move || {
                    let mut rig = Rig::new(SR);
                    rig.select_id(id);
                    if engine == Some(EngineKind::Waveguide) {
                        if let Model::Waveguide(mut p) = rig.model() {
                            p.key_loss = params[0].unwrap_or(p.key_loss);
                            p.leap_loss = params[1].unwrap_or(p.leap_loss);
                            p.octave_loss = params[2].unwrap_or(p.octave_loss);
                            p.leap_ms = params[3].unwrap_or(p.leap_ms);
                            rig.override_model(Model::Waveguide(p));
                        }
                    }
                    let t = instrument_slur(&mut rig, from, to, 90);
                    if std::env::var_os("SLUR_DEBUG").is_some() && t.is_none_or(|t| t.articulated) {
                        eprintln!("  {from}→{to}: {:?}", t.map(|t| (t.glide_ms, t.dip_db)));
                    }
                    t.map(|t| (t.glide_ms, t.dip_db, t.articulated))
                })
            })
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok().flatten()).collect()
    });
    let slurred: Vec<&(f32, f32, bool)> = found.iter().filter(|t| !t.2).collect();
    // Share of the measured slurs (the tracker misses some notes; that is not a re-articulation).
    let share = slurred.len() as f32 / found.len().max(1) as f32;
    Ok((median(slurred.iter().map(|t| t.0)), median(slurred.iter().map(|t| t.1)), share, found.len()))
}

fn slurs(id: &str) -> Result<(), String> {
    let instrument = parse_selection(id).and_then(|s| s.1).ok_or_else(|| format!("{id} names no instrument"))?;
    let reference = slur_reference(instrument);
    println!("{id}: median glide / dip (model | recording)");
    for (c, (label, _)) in SLUR_CLASSES.iter().enumerate() {
        let (glide, dip, share, n) = slur_stats(id, c, 3, [None; 4])?;
        let rec = reference.map_or(String::new(), |r| format!(" | {:>5.1} ms {:>+5.1} dB", r[c].0, r[c].1));
        println!(
            "  {label:<8} {:>3.0}% of {n:<3} measured slurred: {glide:>5.1} ms {dip:>+5.1} dB{rec}",
            share * 100.0
        );
    }
    Ok(())
}

/// Fit the waveguide's key-change losses to the recorded dips, class by class: the largest
/// loss whose median dip does not exceed the recording's, with ≥ 80 % of slurs connected
/// (beyond a cliff the oscillation dies and the slur becomes a re-articulation).
fn fit_slurs(id: &str) -> Result<(), String> {
    let instrument = parse_selection(id).and_then(|s| s.1).ok_or_else(|| format!("{id} names no instrument"))?;
    let reference = slur_reference(instrument).ok_or("no slur references")?;
    let mut fitted = [0.0f32; 3];
    let mut leap_ms = 20.0;
    for (c, (label, _)) in SLUR_CLASSES.iter().enumerate() {
        let target = reference[c].1;
        let eval = |loss: f32, ms: f32| -> Result<(f32, f32), String> {
            let mut params = [None; 4];
            params[c] = Some(loss);
            params[3] = Some(ms);
            let (_, dip, share, _) = slur_stats(id, c, 3, params)?;
            Ok((if share < 0.8 { -40.0 } else { dip }, share))
        };
        let mut best = (f32::INFINITY, 0.0, leap_ms, 0.0);
        let durations: &[f32] = if c == 0 { &[0.0] } else { &[15.0, 30.0, 50.0] };
        for &ms in durations {
            let (mut lo, mut hi) = (0.0f32, 1.0f32);
            for _ in 0..6 {
                let mid = 0.5 * (lo + hi);
                let (dip, _) = eval(mid, ms)?;
                if dip > target {
                    lo = mid
                } else {
                    hi = mid
                }
            }
            let (dip, share) = eval(lo, ms)?;
            let err = (dip - target).abs();
            println!("  {label:<8} leap_ms {ms:>4.0}: loss {lo:.3} → dip {dip:+.1} dB ({:.0}% slurred), recording {target:+.1}", share * 100.0);
            if err < best.0 {
                best = (err, lo, ms, dip);
            }
        }
        fitted[c] = best.1;
        if c == 1 {
            leap_ms = best.2;
        }
    }
    println!(
        "    key_loss: {:.3},\n    leap_loss: {:.3},\n    octave_loss: {:.3},\n    leap_ms: {:.1},",
        fitted[0], fitted[1], fitted[2], leap_ms
    );
    Ok(())
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let gesture = match args.iter().position(|a| a == "--gesture") {
        Some(i) => {
            args.remove(i);
            let g = args.remove(i);
            Gesture::parse(&g).unwrap_or_else(|| {
                eprintln!("--gesture: tongue | accent[:share] | breath:<ms>");
                std::process::exit(2)
            })
        }
        None => Gesture::Tongue,
    };
    let step = match args.iter().position(|a| a == "--step") {
        Some(i) => {
            args.remove(i);
            args.remove(i).parse().unwrap_or(4)
        }
        None => 4,
    };
    match args.first().map(String::as_str) {
        Some("rec") => recordings(&args[1..]),
        Some("model") => {
            for id in &args[1..] {
                if let Err(e) = model(id, gesture, step) {
                    eprintln!("{e}");
                }
            }
        }
        Some("fitslurs") => {
            for id in &args[1..] {
                if let Err(e) = fit_slurs(id) {
                    eprintln!("{e}");
                }
            }
        }
        Some("slurs") => {
            for id in &args[1..] {
                if let Err(e) = slurs(id) {
                    eprintln!("{e}");
                }
            }
        }
        Some("fit") => {
            let budget = args.get(2).and_then(|b| b.parse().ok()).unwrap_or(150);
            if let Err(e) = fit(args.get(1).map_or("", String::as_str), budget) {
                eprintln!("{e}");
            }
        }
        _ => eprintln!("usage: onsets rec <files…> | onsets model <selection…> [--gesture g] | onsets fit <selection> [evaluations] | onsets slurs|fitslurs <selection…>"),
    }
}
