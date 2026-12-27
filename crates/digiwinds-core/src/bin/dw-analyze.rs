//! `dw-analyze`: measure recordings note by note and compare them with an DigiWinds instrument.
//!
//!   dw-analyze [--instrument <id>] [--fit] [--transients] [--max-hz <Hz>] <audio files>...
//!
//! `--fit` tunes the instrument's envelope, dynamics, and noise to the recordings and prints
//! the fitted profile as a Rust literal. `--transients` analyses attacks and releases instead
//! (with `--fit`: fits attack time, tongue noise, and scoop). Dynamics are read from file-name
//! tokens (`pp`, `mf`, `fortissimo`, ...), as in the Iowa MIS and Philharmonia names.
use std::collections::BTreeMap;
use std::process::ExitCode;

use digiwinds_core::analysis::{
    analyze_crescendo, analyze_drift, analyze_notes, analyze_phrase, analyze_transient, analyze_vibrato, anechoic,
    best_match, dynamic_of, fit_attack, fit_crescendo, fit_drift, fit_harmonics, fit_noise, fit_slurs, fit_vibrato,
    median, read_recordings, Audio, BandResidual, Match, Note, Pair, SlurPair, Target, Transient, Transition, Vibrato,
    VibratoPair,
};
use digiwinds_core::instrument::{all_profiles, profile_by_id, Profile};

const FIT_EVALUATIONS: usize = 6000;
/// A crisp EWI tongued attack: breath reaches its target within this time.
const EWI_RAMP_MS: f32 = 10.0;
const ATTACK_ITERATIONS: usize = 8;
const SLUR_ITERATIONS: usize = 16;
const VIBRATO_ITERATIONS: usize = 4;

const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
const DYNAMICS: [&str; 8] = ["ppp", "pp", "p", "mp", "mf", "f", "ff", "fff"];

struct Row {
    file: String,
    dynamic: &'static str,
    note: Note,
    target: Target,
    matched: Option<Match>,
    transient: Option<Transient>,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("dw-analyze: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut profile: Option<Profile> = None;
    let mut fit = false;
    let mut transients = false;
    let mut slurs = false;
    let mut vibrato = false;
    let mut drift = false;
    let mut crescendo = false;
    let mut live: Option<Profile> = None;
    let mut max_hz = 8000.0;
    let mut files = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--instrument" => {
                let id = args.next().ok_or("--instrument needs an id")?;
                let p = profile_by_id(&id).ok_or_else(|| {
                    let ids: Vec<_> = all_profiles().map(|p| p.id).collect();
                    format!("unknown instrument {id}; one of {}", ids.join(", "))
                })?;
                profile = Some(anechoic(p));
                live = Some(Profile { room: 0.0, ..*p });
            }
            "--fit" => fit = true,
            "--transients" => transients = true,
            "--slurs" => slurs = true,
            "--vibrato" => vibrato = true,
            "--drift" => drift = true,
            "--crescendo" => crescendo = true,
            "--max-hz" => max_hz = args.next().and_then(|v| v.parse().ok()).ok_or("--max-hz expects Hz")?,
            "-h" | "--help" => {
                println!(
                    "dw-analyze [--instrument <id>] [--fit] [--transients | --slurs | --vibrato | --drift | --crescendo] [--max-hz <Hz, default 8000>] <audio files>..."
                );
                return Ok(());
            }
            _ => files.push(arg),
        }
    }
    if files.is_empty() {
        return Err("no input files; try --help".into());
    }
    if fit && profile.is_none() {
        return Err("--fit needs --instrument as the starting point".into());
    }
    if slurs {
        return run_slurs(&files, profile.as_ref(), fit);
    }
    if drift {
        return run_drift(&files, live.as_ref(), fit, max_hz);
    }
    if crescendo {
        return run_crescendo(&files, live.as_ref(), fit, max_hz);
    }
    if vibrato {
        return run_vibrato(&files, profile.as_ref(), fit, max_hz);
    }

    let mut rows = Vec::new();
    for (file, read) in files.iter().zip(read_recordings(&files, max_hz)) {
        let notes = match read {
            Ok(notes) => notes,
            Err(e) if files.len() > 1 => {
                eprintln!("skipped: {}", e.lines().next().unwrap_or(&e));
                continue;
            }
            Err(e) => return Err(e),
        };
        let audio = if transients { Some(load(file)?) } else { None };
        for r in notes {
            let transient = audio.as_ref().map(|a| analyze_transient(&a.samples, a.sample_rate, &r.note, max_hz));
            let target = r.target();
            rows.push(Row { file: short(file), dynamic: r.dynamic, note: r.note, target, matched: None, transient });
        }
    }
    if fit && profile.is_none() {
        return Err("--fit needs --instrument as the starting point".into());
    }
    if transients {
        return run_transients(&rows, profile.as_ref(), fit, max_hz);
    }
    if let (true, Some(start)) = (fit, profile) {
        profile = Some(fit_all(&start, &mut rows, max_hz));
    } else if let Some(p) = &profile {
        match_all(p, &mut rows, max_hz);
    }

    print_notes(&rows);
    print_dynamics(&rows);
    if profile.is_some() {
        print_bands(&rows, max_hz);
    }
    if let (true, Some(p)) = (fit, profile) {
        println!(
            "\nfitted profile (anechoic: room, drift, and breath-pitch are zero here; keep the originals)\n{p:#?}"
        );
    }
    Ok(())
}

/// Harmonic fit on the analytic model, then noise regression against rendered matches.
fn fit_all(start: &Profile, rows: &mut [Row], max_hz: f32) -> Profile {
    let targets: Vec<Target> = rows.iter().map(|r| r.target.clone()).collect();
    let fit = fit_harmonics(start, &targets, max_hz, FIT_EVALUATIONS);
    let show = |label: &str, c: &digiwinds_core::analysis::Cost| {
        println!(
            "{label}: cost {:.1}, shape {:.2} dB, level {:.2} dB, breath pp/mf/ff {:.0}/{:.0}/{:.0}",
            c.total, c.shape_db, c.level_db, c.breath[0], c.breath[1], c.breath[2]
        );
    };
    println!("harmonic fit over {} notes ({} evaluations)", targets.len(), fit.evaluations);
    show("  before", &fit.before);
    show("  after ", &fit.after);

    match_all(&fit.profile, rows, max_hz);
    let pairs: Vec<_> = rows.iter().filter_map(|r| r.matched.as_ref().map(|m| (&r.note.spectrum, m))).collect();
    let (fitted, before, after) = fit_noise(&fit.profile, &pairs);
    println!("noise fit: noise/tone residual {before:.1} dB -> {after:.1} dB RMS\n");
    match_all(&fitted, rows, max_hz);
    fitted
}

/// Model matching is the slow part (a dozen renders per note); spread it over all cores.
fn match_all(profile: &Profile, rows: &mut [Row], max_hz: f32) {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let chunk = rows.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        for part in rows.chunks_mut(chunk) {
            scope.spawn(move || {
                for row in part {
                    row.matched = Some(best_match(profile, row.note.midi(), &row.note.spectrum, max_hz));
                }
            });
        }
    });
}

fn print_notes(rows: &[Row]) {
    println!(
        "{:<28} {:>3} {:>5} {:>6} {:>6} {:>5} {:>6} {:>6} {:>6} {:>6} {:>6} {:>7}  {:>6} {:>5} {:>6} {:>6} {:>6}",
        "file",
        "dyn",
        "note",
        "cents",
        "dBFS",
        "cent",
        "H2",
        "H3",
        "H4",
        "N/T",
        "bg/T",
        "atk ms",
        "breath",
        "dist",
        "m.cent",
        "m.N/T",
        "m.dBFS"
    );
    for r in rows {
        let s = &r.note.spectrum;
        let rel = |k: usize| s.relative_db(k) - s.relative_db(1);
        print!(
            "{:<28} {:>3} {:>5} {:>+6.1} {:>6.1} {:>5.2} {:>6.1} {:>6.1} {:>6.1} {:>6.1} {:>6.1} {:>7.0}",
            r.file,
            r.dynamic,
            note_name(r.note.midi()),
            r.note.cents(),
            s.level_db,
            s.centroid(),
            rel(2),
            rel(3),
            rel(4),
            s.noise_to_tone_db(),
            r.note.background_to_tone_db,
            r.note.attack_ms
        );
        match &r.matched {
            Some(m) => println!(
                "  {:>6} {:>5.1} {:>6.2} {:>6.1} {:>6.1}",
                m.breath,
                m.distance_db,
                m.model.centroid(),
                m.model.noise_to_tone_db(),
                m.model.level_db
            ),
            None => println!(),
        }
    }
}

fn print_dynamics(rows: &[Row]) {
    let mut groups: BTreeMap<usize, Vec<&Row>> = BTreeMap::new();
    for r in rows {
        groups.entry(DYNAMICS.iter().position(|d| *d == r.dynamic).unwrap_or(usize::MAX)).or_default().push(r);
    }
    println!("\nper dynamic (means)");
    println!(
        "{:>4} {:>5} {:>7} {:>6} {:>6} {:>7}  {:>6} {:>6} {:>7} {:>7} {:>7}",
        "dyn", "notes", "dBFS", "cent", "N/T", "atk ms", "breath", "dist", "m.cent", "m.N/T", "m.dBFS"
    );
    let mut levels = Vec::new();
    for group in groups.values() {
        let mean = |f: &dyn Fn(&Row) -> f32| {
            let v: Vec<f32> = group.iter().map(|r| f(r)).filter(|x| x.is_finite()).collect();
            v.iter().sum::<f32>() / v.len().max(1) as f32
        };
        let rec_level = mean(&|r| r.note.spectrum.level_db);
        print!(
            "{:>4} {:>5} {:>7.1} {:>6.2} {:>6.1} {:>7.0}",
            group[0].dynamic,
            group.len(),
            rec_level,
            mean(&|r| r.note.spectrum.centroid()),
            mean(&|r| r.note.spectrum.noise_to_tone_db()),
            mean(&|r| r.note.attack_ms)
        );
        if group[0].matched.is_some() {
            let m = |f: &dyn Fn(&Match) -> f32| mean(&|r: &Row| r.matched.as_ref().map_or(f32::NAN, f));
            let model_level = m(&|x| x.model.level_db);
            println!(
                "  {:>6.0} {:>6.1} {:>7.2} {:>7.1} {:>7.1}",
                m(&|x| x.breath as f32),
                m(&|x| x.distance_db),
                m(&|x| x.model.centroid()),
                m(&|x| x.model.noise_to_tone_db()),
                model_level
            );
            levels.push((group[0].dynamic, rec_level, model_level));
        } else {
            println!();
        }
    }
    if let (Some(first), Some(last)) = (levels.first(), levels.last()) {
        if levels.len() > 1 {
            println!(
                "level span {} -> {}: recording {:+.1} dB, model at matched breath {:+.1} dB",
                first.0,
                last.0,
                last.1 - first.1,
                last.2 - first.2
            );
        }
    }
}

/// Where the model's spectral envelope is too weak (+) or too strong (−), by third-octave band.
fn print_bands(rows: &[Row], max_hz: f32) {
    let mut all = BandResidual::default();
    let mut by_dyn: BTreeMap<&str, BandResidual> = BTreeMap::new();
    for r in rows {
        if let Some(m) = &r.matched {
            all.add(&r.note.spectrum, &m.model, max_hz);
            by_dyn.entry(r.dynamic).or_default().add(&r.note.spectrum, &m.model, max_hz);
        }
    }
    println!("\nenvelope residual, recording − model (dB, third-octave bands)");
    print!("{:>7} {:>7} {:>5}", "Hz", "all", "n");
    for d in by_dyn.keys() {
        print!(" {d:>6}");
    }
    println!();
    for (hz, mean, n) in all.bands() {
        print!("{hz:>7.0} {mean:>+7.1} {n:>5}");
        for residual in by_dyn.values() {
            match residual.bands().find(|(h, _, _)| (*h - hz).abs() < 1.0) {
                Some((_, v, _)) => print!(" {v:>+6.1}"),
                None => print!(" {:>6}", "-"),
            }
        }
        println!();
    }
}

/// Loads each file and yields its notes (skipping unreadable files).
fn notes_of(files: &[String], max_hz: f32, mut each: impl FnMut(&str, &Audio, Note)) {
    for file in files {
        match load(file) {
            Ok(audio) => {
                for note in analyze_notes(&audio.samples, audio.sample_rate, max_hz) {
                    each(file, &audio, note);
                }
            }
            Err(e) => eprintln!("skipped: {}", e.lines().next().unwrap_or(&e)),
        }
    }
}

/// Non-vibrato sustained notes: pitch and level wander (micro-drift).
fn run_drift(files: &[String], profile: Option<&Profile>, fit: bool, max_hz: f32) -> Result<(), String> {
    let mut recs: Vec<(Note, digiwinds_core::analysis::Drift)> = Vec::new();
    notes_of(files, max_hz, |_, audio, note| {
        if let Some(d) = analyze_drift(&audio.samples, audio.sample_rate, &note) {
            recs.push((note, d));
        }
    });
    let pitch = median(recs.iter().map(|(_, d)| d.pitch_cents));
    let level = median(recs.iter().map(|(_, d)| d.level_db));
    println!(
        "recording: {} notes, drift median {pitch:.2} cents, {level:.2} dB (std around a 0.5 s moving average)",
        recs.len()
    );
    let (Some(start), true) = (profile, fit) else { return Ok(()) };
    let (fitted, [p, l]) = fit_drift(start, &recs);
    println!("model {}: pitch floor {:.2} (zero jitter), before {:.2}, after {:.2} cents", start.id, p.1, p.2, p.3);
    println!("model {}: level floor {:.2} (zero jitter), before {:.2}, after {:.2} dB", start.id, l.1, l.2, l.3);
    println!(
        "\nfitted (was):\n  jitter_cents: {:.2} ({:.2})\n  jitter_db: {:.2} ({:.2})",
        fitted.jitter_cents, start.jitter_cents, fitted.jitter_db, start.jitter_db
    );
    Ok(())
}

/// Long crescendo–decrescendo notes: pitch and brightness against level.
fn run_crescendo(files: &[String], profile: Option<&Profile>, fit: bool, max_hz: f32) -> Result<(), String> {
    let mut recs: Vec<(Note, digiwinds_core::analysis::Crescendo)> = Vec::new();
    println!("{:<44} {:>5} {:>7} {:>9} {:>9}", "file", "note", "span dB", "cents/dB", "brt/dB");
    notes_of(files, max_hz, |file, audio, note| {
        if let Some(c) = analyze_crescendo(&audio.samples, audio.sample_rate, &note, None) {
            let name: String = file.rsplit('/').next().unwrap_or(file).chars().take(44).collect();
            println!(
                "{name:<44} {:>5} {:>7.1} {:>+9.3} {:>+9.4}",
                note_name(note.midi()),
                c.span_db,
                c.cents_per_db,
                c.bright_per_db
            );
            recs.push((note, c));
        }
    });
    println!(
        "\nrecording: {} notes, median {:+.3} cents/dB, brightness {:+.4}/dB",
        recs.len(),
        median(recs.iter().map(|(_, c)| c.cents_per_db)),
        median(recs.iter().map(|(_, c)| c.bright_per_db))
    );
    let Some(start) = profile else { return Ok(()) };
    let model: Vec<_> = recs
        .iter()
        .filter_map(|(n, c)| digiwinds_core::analysis::model_crescendo(start, n.midi(), c.span_db))
        .collect();
    println!(
        "model {}: median {:+.3} cents/dB, brightness {:+.4}/dB (breath ramp {}..{} over 3 s)",
        start.id,
        median(model.iter().map(|c| c.cents_per_db)),
        median(model.iter().map(|c| c.bright_per_db)),
        12,
        124
    );
    if fit {
        let (fitted, (rec, before, after)) = fit_crescendo(start, &recs);
        println!("breath-pitch fit: recording {rec:+.3}, model before {before:+.3}, after {after:+.3} cents/dB");
        println!(
            "\nfitted (was):\n  breath_pitch_cents: {:.1} ({:.1})",
            fitted.breath_pitch_cents, start.breath_pitch_cents
        );
    }
    Ok(())
}

/// Sustained notes with vibrato: how level and brightness move with pitch.
fn run_vibrato(files: &[String], profile: Option<&Profile>, fit: bool, max_hz: f32) -> Result<(), String> {
    let mut recs: Vec<(&'static str, Note, Vibrato)> = Vec::new();
    println!(
        "{:<28} {:>3} {:>5} {:>6} {:>6} {:>6} {:>8} {:>6} {:>8} {:>6}",
        "file", "dyn", "note", "rate", "cents", "dB", "dB/st", "phase", "brt/st", "phase"
    );
    for file in files {
        let audio = match load(file) {
            Ok(a) => a,
            Err(e) => {
                eprintln!("skipped: {}", e.lines().next().unwrap_or(&e));
                continue;
            }
        };
        let dynamic = dynamic_of(file).0;
        for note in analyze_notes(&audio.samples, audio.sample_rate, max_hz) {
            if let Some(v) = analyze_vibrato(&audio.samples, audio.sample_rate, &note) {
                println!("{:<28} {:>3} {:>5} {}", short(file), dynamic, note_name(note.midi()), vibrato_cells(&v));
                recs.push((dynamic, note, v));
            }
        }
    }
    let summary = |label: &str, items: &[(&'static str, Vibrato)]| {
        println!("\n{label}: medians per dynamic");
        println!(
            "{:>4} {:>5} {:>6} {:>6} {:>6} {:>8} {:>6} {:>8} {:>6}",
            "dyn", "notes", "rate", "cents", "dB", "dB/st", "phase", "brt/st", "phase"
        );
        let mut groups: BTreeMap<usize, Vec<&Vibrato>> = BTreeMap::new();
        for (d, v) in items {
            groups.entry(DYNAMICS.iter().position(|x| x == d).unwrap_or(usize::MAX)).or_default().push(v);
        }
        for (key, g) in &groups {
            let m = |f: fn(&Vibrato) -> f32| median(g.iter().map(|v| f(v)));
            let v = Vibrato {
                rate_hz: m(|v| v.rate_hz),
                extent_cents: m(|v| v.extent_cents),
                level_db: m(|v| v.level_db),
                level_per_semitone: m(|v| v.level_per_semitone),
                level_phase_deg: m(|v| v.level_phase_deg),
                bright_per_semitone: m(|v| v.bright_per_semitone),
                bright_phase_deg: m(|v| v.bright_phase_deg),
            };
            println!("{:>4} {:>5} {}", DYNAMICS.get(*key).copied().unwrap_or("?"), g.len(), vibrato_cells(&v));
        }
    };
    summary("recording", &recs.iter().map(|(d, _, v)| (*d, *v)).collect::<Vec<_>>());
    let Some(start) = profile else { return Ok(()) };
    let dynamics: Vec<&'static str> = recs.iter().map(|(d, _, _)| *d).collect();
    let (fitted, before, after) = fit_vibrato(start, &recs, if fit { VIBRATO_ITERATIONS } else { 0 });
    let tagged = |pairs: &[VibratoPair]| pairs.iter().zip(&dynamics).map(|(q, d)| (*d, q.model)).collect::<Vec<_>>();
    summary(&format!("model {} (same bite vibrato as pitch bend)", start.id), &tagged(&before));
    if fit {
        summary("model after vibrato fit", &tagged(&after));
        println!("\nfitted (was):");
        println!("  vibrato_level_db: {:.2} ({:.2})", fitted.vibrato_level_db, start.vibrato_level_db);
        println!("  vibrato_bright: {:.3} ({:.3})", fitted.vibrato_bright, start.vibrato_bright);
    }
    Ok(())
}

fn vibrato_cells(v: &Vibrato) -> String {
    format!(
        "{:>6.2} {:>6.1} {:>6.2} {:>+8.2} {:>+6.0} {:>+8.3} {:>+6.0}",
        v.rate_hz,
        v.extent_cents,
        v.level_db,
        v.level_per_semitone,
        v.level_phase_deg,
        v.bright_per_semitone,
        v.bright_phase_deg
    )
}

/// Legato phrases and trills: transitions between connected notes.
fn run_slurs(files: &[String], profile: Option<&Profile>, fit: bool) -> Result<(), String> {
    let mut recs: Vec<(Transition, u8)> = Vec::new();
    println!("{:<44} {:>5} {:>5} {:>6} {:>6}  {:>6} {:>6}", "file", "slurs", "artic", "glide", "dip", "step", "leap");
    for file in files {
        let audio = match load(file) {
            Ok(a) => a,
            Err(e) => {
                eprintln!("skipped: {}", e.lines().next().unwrap_or(&e));
                continue;
            }
        };
        let ts = analyze_phrase(&audio.samples, audio.sample_rate);
        let breath = breath_for(dynamic_of(file).0);
        let slurred: Vec<&Transition> = ts.iter().filter(|t| !t.articulated).collect();
        let glide = |f: &dyn Fn(&&Transition) -> bool| median(slurred.iter().filter(|t| f(t)).map(|t| t.glide_ms));
        println!(
            "{:<44} {:>5} {:>5} {:>6.1} {:>+6.1}  {:>6.1} {:>6.1}",
            file.rsplit('/').next().unwrap_or(file).chars().take(44).collect::<String>(),
            slurred.len(),
            ts.len() - slurred.len(),
            median(slurred.iter().map(|t| t.glide_ms)),
            median(slurred.iter().map(|t| t.dip_db)),
            glide(&|t| t.interval().abs() <= 2),
            glide(&|t| t.interval().abs() > 2),
        );
        recs.extend(ts.into_iter().map(|t| (t, breath)));
    }
    let rec_pairs: Vec<SlurPair> = recs.iter().map(|(t, _)| SlurPair { rec: *t, model: *t, leap: false }).collect();
    print_slur_summary("recording", &rec_pairs, |q| q.rec);
    let Some(start) = profile else { return Ok(()) };
    let (fitted, before, after) = fit_slurs(start, &recs, if fit { SLUR_ITERATIONS } else { 0 });
    print_slur_summary(
        &format!("model {} (EWI legato: new note-on, old note-off 3 ms later)", start.id),
        &before,
        |q| q.model,
    );
    if fit {
        print_slur_summary("model after slur fit", &after, |q| q.model);
        println!("\nfitted (was):");
        for (name, new, old) in [
            ("slur_ms", fitted.slur_ms, start.slur_ms),
            ("slur_dip", fitted.slur_dip, start.slur_dip),
            ("leap_dip", fitted.leap_dip, start.leap_dip),
            ("octave_dip", fitted.octave_dip, start.octave_dip),
            ("octave_seed", fitted.octave_seed, start.octave_seed),
        ] {
            println!("  {name}: {new:.3} ({old:.3})");
        }
    }
    Ok(())
}

fn print_slur_summary(label: &str, pairs: &[SlurPair], pick: fn(&SlurPair) -> Transition) {
    println!("\n{label}: medians over slurred transitions");
    println!("{:>18} {:>6} {:>8} {:>7}", "interval", "count", "glide ms", "dip dB");
    type Group = (&'static str, fn(i32) -> bool);
    let groups: [Group; 3] = [
        ("step (1-2)", |i| i.abs() <= 2),
        ("leap (3-11)", |i| (3..12).contains(&i.abs())),
        ("octave+ (12+)", |i| i.abs() >= 12),
    ];
    for (name, test) in groups {
        let ts: Vec<Transition> = pairs.iter().map(pick).filter(|t| !t.articulated && test(t.interval())).collect();
        if !ts.is_empty() {
            println!(
                "{name:>18} {:>6} {:>8.1} {:>+7.1}",
                ts.len(),
                median(ts.iter().map(|t| t.glide_ms)),
                median(ts.iter().map(|t| t.dip_db))
            );
        }
    }
    let articulated = pairs.iter().map(pick).filter(|t| t.articulated).count();
    if articulated > 0 {
        println!("{:>18} {articulated:>6}  (dip below -20 dB: re-tongued, not slurred)", "articulated");
    }
}

/// Breath prior per dynamic, as in the harmonic fit.
fn breath_for(dynamic: &str) -> u8 {
    match dynamic {
        "ppp" | "pp" => 40,
        "p" => 60,
        "mp" => 72,
        "f" => 105,
        "ff" | "fff" => 120,
        _ => 85,
    }
}

fn run_transients(rows: &[Row], profile: Option<&Profile>, fit: bool, max_hz: f32) -> Result<(), String> {
    let recs: Vec<(&'static str, Note, Transient)> =
        rows.iter().filter_map(|r| r.transient.map(|t| (r.dynamic, r.note.clone(), t))).collect();
    println!(
        "{:<28} {:>3} {:>5} {:>6} {:>6} {:>6} {:>6} {:>6} {:>7} {:>6} {:>6} {:>6} {:>7}",
        "file", "dyn", "note", "rise1", "rise2", "rise3", "rise4", "over", "onsetN", "c5ms", "c15ms", "c30ms", "rel ms"
    );
    for r in rows {
        if let Some(t) = &r.transient {
            println!("{:<28} {:>3} {:>5} {}", r.file, r.dynamic, note_name(r.note.midi()), transient_cells(t));
        }
    }
    let Some(start) = profile else {
        print_transient_summary("recording", &recs.iter().map(|(d, _, t)| (*d, *t)).collect::<Vec<_>>());
        return Ok(());
    };
    let iterations = if fit { ATTACK_ITERATIONS } else { 0 };
    let (fitted, before, after) = fit_attack(start, &recs, EWI_RAMP_MS, max_hz, iterations);
    let rec: Vec<_> = before.iter().map(|q| (q.dynamic, q.rec)).collect();
    let model = |pairs: &[Pair]| pairs.iter().map(|q| (q.dynamic, q.model)).collect::<Vec<_>>();
    print_transient_summary("recording", &rec);
    print_transient_summary(&format!("model {} (EWI attack, breath ramp {EWI_RAMP_MS} ms)", start.id), &model(&before));
    if fit {
        print_transient_summary("model after attack fit", &model(&after));
        println!("\nfitted (was):");
        for (name, new, old) in [
            ("attack_ms", fitted.attack_ms, start.attack_ms),
            ("attack_pitch_exp", fitted.attack_pitch_exp, start.attack_pitch_exp),
            ("attack_drive_exp", fitted.attack_drive_exp, start.attack_drive_exp),
            ("accent_db", fitted.accent_db, start.accent_db),
            ("chiff", fitted.chiff, start.chiff),
            ("tongue_noise", fitted.tongue_noise, start.tongue_noise),
            ("tongue_breath_exp", fitted.tongue_breath_exp, start.tongue_breath_exp),
            ("scoop_cents", fitted.scoop_cents, start.scoop_cents),
        ] {
            println!("  {name}: {new:.3} ({old:.3})");
        }
    }
    Ok(())
}

fn transient_cells(t: &Transient) -> String {
    format!(
        "{:>6.1} {:>6.1} {:>6.1} {:>6.1} {:>+6.1} {:>7.1} {:>+6.0} {:>+6.0} {:>+6.0} {:>7.0}",
        t.rise_ms[0],
        t.rise_ms[1],
        t.rise_ms[2],
        t.rise_ms[3],
        t.overshoot_db,
        t.onset_noise_db,
        t.onset_cents[0],
        t.onset_cents[1],
        t.onset_cents[2],
        t.release_ms
    )
}

/// Medians per dynamic: transients vary a lot from note to note.
fn print_transient_summary(label: &str, items: &[(&'static str, Transient)]) {
    println!("\n{label}: medians per dynamic");
    println!(
        "{:>4} {:>5} {:>6} {:>6} {:>6} {:>6} {:>6} {:>7} {:>6} {:>6} {:>6} {:>7}",
        "dyn", "notes", "rise1", "rise2", "rise3", "rise4", "over", "onsetN", "c5ms", "c15ms", "c30ms", "rel ms"
    );
    let mut groups: BTreeMap<usize, Vec<&Transient>> = BTreeMap::new();
    for (d, t) in items {
        groups.entry(DYNAMICS.iter().position(|x| x == d).unwrap_or(usize::MAX)).or_default().push(t);
    }
    for (key, group) in &groups {
        let m = |f: fn(&Transient) -> f32| median(group.iter().map(|t| f(t)));
        let t = Transient {
            rise_ms: [m(|t| t.rise_ms[0]), m(|t| t.rise_ms[1]), m(|t| t.rise_ms[2]), m(|t| t.rise_ms[3])],
            overshoot_db: m(|t| t.overshoot_db),
            onset_noise_db: m(|t| t.onset_noise_db),
            onset_cents: [m(|t| t.onset_cents[0]), m(|t| t.onset_cents[1]), m(|t| t.onset_cents[2])],
            release_ms: m(|t| t.release_ms),
        };
        let name = DYNAMICS.get(*key).copied().unwrap_or("?");
        println!("{name:>4} {:>5} {}", group.len(), transient_cells(&t));
    }
}

fn load(file: &str) -> Result<Audio, String> {
    digiwinds_core::analysis::load_file(file)
}

/// Short (`pp`, `mf`) and Philharmonia (`pianissimo`, `mezzo-forte`) dynamic names.
fn short(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.chars().take(28).collect()
}

fn note_name(midi: u8) -> String {
    format!("{}{}", NAMES[midi as usize % 12], midi as i32 / 12 - 1)
}
