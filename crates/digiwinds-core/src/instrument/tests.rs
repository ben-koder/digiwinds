//! Behavior tests for the spectral instruments against acoustic cues from the literature.

use super::*;
use crate::synth::midi_hz;

const SR: f32 = 48_000.0;

/// Test copy without drift, room, or breath-pitch coupling, so harmonics sit exactly on k·f0.
fn steady(p: &Profile) -> &'static Profile {
    Box::leak(Box::new(Profile { jitter_cents: 0.0, jitter_db: 0.0, room: 0.0, breath_pitch_cents: 0.0, ..*p }))
}

fn no_noise(p: &'static Profile) -> &'static Profile {
    Box::leak(Box::new(Profile { noise_level: 0.0, tongue_noise: 0.0, slur_noise: 0.0, ..*p }))
}

fn render(inst: &mut SpectralInstrument, seconds: f32) -> Vec<f32> {
    let mut out = vec![0.0; (seconds * SR) as usize];
    inst.render(&mut out);
    out
}

/// Note-on with breath already rising `rise` units in the same instant (hard tongue when large).
fn start(p: &'static Profile, note: u8, breath: u8, rise: bool) -> SpectralInstrument {
    let mut inst = SpectralInstrument::new(SR, p);
    if rise {
        inst.midi(0xb0, 2, 0);
        render(&mut inst, 0.02);
        inst.midi(0xb0, 2, breath);
    } else {
        inst.midi(0xb0, 2, breath);
        render(&mut inst, 0.02);
    }
    inst.midi(0x90, note, 100);
    inst
}

/// Seconds from note-on to half the steady level for a breath attack as the EWI sends it:
/// breath rising over 150 ms, note-on at its threshold.
fn breath_attack_half(p: &'static Profile, note: u8, breath: u8) -> f32 {
    let mut inst = SpectralInstrument::new(SR, p);
    inst.midi(0xb0, 2, 0);
    render(&mut inst, 0.02);
    let mut buf = Vec::new();
    for k in 1..=21u32 {
        inst.midi(0xb0, 2, (breath as u32 * k / 21) as u8);
        if k == 2 {
            inst.midi(0x90, note, 100);
        }
        if k >= 2 {
            buf.extend(render(&mut inst, 0.007));
        } else {
            render(&mut inst, 0.007);
        }
    }
    buf.extend(render(&mut inst, 0.5));
    let win = (SR * 0.002) as usize;
    let steady = rms(&buf[buf.len() - 4800..]);
    buf.chunks(win).position(|c| rms(c) >= 0.5 * steady).map_or(f32::INFINITY, |i| (i * win) as f32 / SR)
}

fn rms(buf: &[f32]) -> f32 {
    (buf.iter().map(|s| s * s).sum::<f32>() / buf.len().max(1) as f32).sqrt()
}

fn peak(buf: &[f32]) -> f32 {
    buf.iter().fold(0.0f32, |p, s| p.max(s.abs()))
}

fn db(ratio: f32) -> f32 {
    20.0 * ratio.max(1e-12).log10()
}

/// Amplitude of the sinusoid at `hz` (Hann-windowed single-bin DFT).
fn amplitude_at(buf: &[f32], hz: f32) -> f32 {
    let n = buf.len();
    let (mut re, mut im) = (0.0f64, 0.0f64);
    for (i, &x) in buf.iter().enumerate() {
        let w = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n as f64).cos();
        let ph = std::f64::consts::TAU * hz as f64 * i as f64 / SR as f64;
        re += w * x as f64 * ph.cos();
        im -= w * x as f64 * ph.sin();
    }
    (4.0 * (re * re + im * im).sqrt() / n as f64) as f32
}

fn harmonics(p: &'static Profile, note: u8, breath: u8, count: usize) -> Vec<f32> {
    let mut inst = start(no_noise(steady(p)), note, breath, false);
    render(&mut inst, 0.4);
    let buf = render(&mut inst, 0.25);
    let f0 = midi_hz(note as f32);
    (1..=count).map(|k| amplitude_at(&buf, f0 * k as f32)).collect()
}

fn centroid(h: &[f32]) -> f32 {
    let total: f32 = h.iter().sum();
    h.iter().enumerate().map(|(k, a)| (k + 1) as f32 * a).sum::<f32>() / total
}

/// Noise-to-tone ratio in dB while sustaining. Tone and noise paths are independent, so
/// subtracting a noise-free render leaves exactly the noise.
fn noise_to_tone(p: &Profile, note: u8, breath: u8) -> f32 {
    let with = steady(p);
    let tone_only = no_noise(with);
    let mut a = start(with, note, breath, false);
    let mut b = start(tone_only, note, breath, false);
    render(&mut a, 0.3);
    render(&mut b, 0.3);
    let full = render(&mut a, 0.5);
    let tone = render(&mut b, 0.5);
    let noise: Vec<f32> = full.iter().zip(&tone).map(|(f, t)| f - t).collect();
    db(rms(&noise) / rms(&tone))
}

/// Seconds until the tone's short-term RMS first reaches half its steady value.
fn time_to_half(mut inst: SpectralInstrument) -> f32 {
    let buf = render(&mut inst, 0.6);
    let win = (SR * 0.002) as usize;
    let steady = rms(&buf[buf.len() - 4800..]);
    buf.chunks(win).position(|c| rms(c) >= 0.5 * steady).map_or(f32::INFINITY, |i| (i * win) as f32 / SR)
}

#[test]
fn every_profile_is_finite_bounded_and_silent_without_a_note() {
    for p in PROFILES {
        let mut idle = SpectralInstrument::new(SR, p);
        idle.midi(0xb0, 2, 127);
        assert!(peak(&render(&mut idle, 0.1)) < 1e-6, "{} sounds without a note", p.name);
        for note in (34..=100).step_by(6) {
            let mut inst = start(p, note, 127, true);
            let out = render(&mut inst, 0.4);
            assert!(out.iter().all(|s| s.is_finite()), "{} note {note} not finite", p.name);
            let pk = peak(&out);
            assert!(pk < 0.95, "{} note {note} peaked at {pk}", p.name);
            assert!(rms(&out[out.len() / 2..]) > 0.02, "{} note {note} too quiet", p.name);
        }
    }
}

#[test]
fn brightness_grows_faster_than_loudness_worman() {
    for (p, note) in [(&CLARINET, 55), (&TENOR_SAX, 50), (&TRUMPET, 62), (&FLUTE, 72)] {
        let soft = harmonics(p, note, 40, 12);
        let loud = harmonics(p, note, 110, 12);
        let fundamental = (loud[0] / soft[0]).ln();
        let third = (loud[2] / soft[2]).ln();
        println!(
            "{:<10} centroid soft {:.2} loud {:.2}; H3 grows as H1^{:.2}",
            p.name,
            centroid(&soft),
            centroid(&loud),
            third / fundamental
        );
        assert!(centroid(&loud) > centroid(&soft) * 1.15, "{} does not brighten", p.name);
        assert!(third / fundamental > 1.5, "{} H3 grows only as H1^{:.2}", p.name, third / fundamental);
    }
}

#[test]
fn clarinet_chalumeau_is_odd_and_clarion_less_so() {
    let low = harmonics(&CLARINET, 55, 100, 5);
    let odd_even = db((low[0] + low[2]) / (low[1] + low[3]));
    println!("clarinet G3 odd/even {odd_even:.1} dB");
    assert!(odd_even > 15.0, "chalumeau even harmonics too strong: {odd_even:.1} dB");
    let sax = harmonics(&TENOR_SAX, 55, 100, 5);
    assert!(db((sax[0] + sax[2]) / (sax[1] + sax[3])) < 8.0, "sax should have all harmonics");
    let high = harmonics(&CLARINET, 72, 100, 3);
    let low_ratio = db(low[1] / low[0]);
    let high_ratio = db(high[1] / high[0]);
    assert!(high_ratio > low_ratio + 6.0, "clarion H2 {high_ratio:.1} vs chalumeau {low_ratio:.1}");
}

/// Measured on the Iowa recordings: the flute is the breathiest; flute noise rises with pitch,
/// clarinet noise falls (low chalumeau notes are relatively breathy), sax and trumpet are flat.
#[test]
fn noise_follows_the_recordings() {
    let mut ntr = Vec::new();
    for p in PROFILES {
        let mid = noise_to_tone(p, p.ref_note as u8, 90);
        let low = noise_to_tone(p, p.ref_note as u8 - 12, 90);
        let high = noise_to_tone(p, p.ref_note as u8 + 12, 90);
        println!("{:<10} noise/tone {mid:+.1} dB (octave below {low:+.1}, above {high:+.1})", p.name);
        if p.noise_pitch_exp >= 0.3 {
            assert!(high > low + 2.0, "{} noise should rise with pitch", p.name);
        } else if p.noise_pitch_exp <= -0.3 {
            assert!(high < low - 2.0, "{} noise should fall with pitch", p.name);
        }
        ntr.push((p.id, mid));
    }
    let flute = ntr.iter().find(|(id, _)| *id == "flute").unwrap().1;
    assert!(ntr.iter().all(|(id, v)| *id == "flute" || *v < flute), "flute must be the breathiest: {ntr:?}");
}

#[test]
fn hard_tongue_speaks_faster_and_high_notes_speak_faster() {
    for p in PROFILES {
        let tone = no_noise(steady(p));
        let r = p.ref_note as u8;
        let hard = time_to_half(start(tone, r, 100, true));
        let soft = breath_attack_half(tone, r, 100);
        let low = time_to_half(start(tone, r - 12, 100, true));
        let high = time_to_half(start(tone, r + 12, 100, true));
        println!(
            "{:<10} half level: hard {:.0} ms, breath attack {:.0} ms; octave below {:.0} ms, above {:.0} ms",
            p.name,
            hard * 1e3,
            soft * 1e3,
            low * 1e3,
            high * 1e3
        );
        // Upper bounds from the normal tongue at ff (Iowa MIS 10→90 % rise: sax 22, trumpet 22,
        // clarinet 20, flute 110 ms). The Philharmonia notes (sax 4 ms) are accents, not the norm.
        let limit = match p.id {
            "flute" => 0.15,
            "clarinet" => 0.05,
            // 10→90 % rise 36 ms at mf, 44 ms at ff.
            "french-horn" => 0.06,
            _ => 0.04,
        };
        assert!(hard < limit, "{} hard attack {hard}", p.name);
        assert!(soft > hard && soft < 0.3, "{} breath attack {soft}", p.name);
        assert!(high < low, "{} high notes should speak faster", p.name);
    }
}

#[test]
fn tongued_onset_is_audible_within_15ms() {
    for p in PROFILES {
        let mut inst = start(steady(p), p.ref_note as u8, 100, true);
        // A normal tongue rises 10 → 90 % in 20–35 ms (Iowa MIS), starting with the breath step,
        // which the EWI sends ~9 ms before its note-on: −30 dB within 15 ms of note-on (silence
        // is below −60 dB, so this still catches added latency).
        let onset = render(&mut inst, 0.015);
        let later = render(&mut inst, 0.3);
        let ratio = db(rms(&onset[onset.len() - 48..]) / rms(&later[later.len() - 4800..]));
        assert!(ratio > -30.0, "{} onset {ratio:.1} dB below steady", p.name);
    }
}

#[test]
fn fast_legato_never_drops_out_and_leaps_switch_faster_than_steps_blur() {
    for p in PROFILES {
        let mut inst = start(no_noise(steady(p)), 62, 100, false);
        let sustain = rms(&render(&mut inst, 0.3)[7200..]);
        let mut prev = 62u8;
        for step in 0..30u8 {
            let next = 62 + (step * 5) % 9;
            inst.midi(0x90, next, 100);
            inst.midi(0x80, prev, 0);
            prev = next;
            let out = render(&mut inst, 0.06);
            // Above −20 dB is a slur by the analyzer's definition (recorded trumpet leaps dip −14 dB).
            assert!(rms(&out) > 0.1 * sustain, "{} dropout at step {step}", p.name);
        }
        // Measured on Philharmonia legato and trills: a slur is a change of oscillation regime,
        // so leaps switch pitch at once while the two overlapping pitches of a step blur briefly.
        let quiet = no_noise(steady(p));
        let glide = |to: u8| crate::analysis::phrase::model_slur(quiet, 62, to, 90).map_or(f32::NAN, |t| t.glide_ms);
        let (step, leap) = (glide(64), glide(69));
        if p.leap_glide_ms > 0.0 {
            assert!((leap - p.leap_glide_ms).abs() < 15.0, "{}: leap {leap} ms", p.name);
        } else {
            assert!(leap <= step && leap < 5.0, "{}: step {step} ms, leap {leap} ms", p.name);
        }
    }
}

#[test]
fn release_decays_to_exact_silence() {
    for p in PROFILES {
        let mut inst = start(p, p.ref_note as u8, 100, true);
        render(&mut inst, 0.3);
        inst.midi(0x80, p.ref_note as u8, 0);
        inst.midi(0xb0, 2, 0);
        let first = render(&mut inst, 0.005);
        assert!(peak(&first) > 0.01, "{} release cut hard", p.name);
        let tail = render(&mut inst, 5.0);
        assert!(peak(&tail[tail.len() - 512..]) == 0.0, "{} left residue", p.name);
    }
}

#[test]
fn render_is_deterministic() {
    let a = render(&mut start(&TENOR_SAX, 60, 90, true), 0.2);
    let b = render(&mut start(&TENOR_SAX, 60, 90, true), 0.2);
    assert_eq!(a, b);
}

#[test]
fn breath_floor_silences_idle_breath() {
    let mut inst = SpectralInstrument::new(SR, &FLUTE);
    Instrument::set_breath_floor(&mut inst, 26);
    inst.midi(0xb0, 2, 25);
    inst.midi(0x90, 72, 100);
    let out = render(&mut inst, 0.2);
    assert!(peak(&out) < 1e-4, "idle breath leaked: {}", peak(&out));
}

#[test]
fn rig_switches_instruments_by_id() {
    let mut rig = Rig::new(SR);
    assert_eq!(rig.selection_id(), EWI_ID);
    rig.midi(0xb0, 2, 100);
    rig.midi(0x90, 60, 100);
    let mut out = vec![0.0; 4800];
    rig.render(&mut out);
    assert_eq!(peak(&out), 0.0, "EWI without a patch must be silent");
    assert!(rig.select_id("flute"));
    assert_eq!(rig.selection_id(), "flute");
    assert!(!rig.select_id("kazoo"));
    assert!(!rig.select_id("waveguide:kazoo"));
    assert_eq!(rig.selection_id(), "flute");
    rig.midi(0xb0, 2, 100);
    rig.midi(0x90, 72, 100);
    rig.render(&mut out);
    assert!(rms(&out[2400..]) > 0.02);
}

#[test]
fn rig_keeps_the_instrument_across_engines() {
    let mut rig = Rig::new(SR);
    assert!(rig.select_id("waveguide:clarinet"));
    assert_eq!((rig.engine(), rig.instrument()), (EngineKind::Waveguide, "clarinet"));
    assert_eq!(rig.selection_id(), "waveguide:clarinet");
    // A bare instrument id keeps the modelled engine; an engine id keeps the instrument.
    assert!(rig.select_id("trumpet"));
    assert_eq!(rig.selection_id(), "waveguide:trumpet");
    assert!(rig.select_id("spectral"));
    assert_eq!(rig.selection_id(), "trumpet");
    assert!(rig.select_id("ewi"));
    assert_eq!(rig.instrument(), "trumpet");
    // From the EWI emulation, a bare instrument implies the spectral engine.
    assert!(rig.select_id("flute"));
    assert_eq!(rig.engine(), EngineKind::Spectral);
    // Classic variants are spectral voicings; the waveguide plays their family.
    assert!(rig.select_id("waveguide:clarinet-classic"));
    assert_eq!(rig.instrument(), "clarinet");
}

/// Normal EWI tonguing (a breath step to mf, as the EWI sends it) must not click or flare: the
/// onset's high band stays near the sustain's (Iowa MIS sax: −9 dB) and the accent moderate.
#[test]
fn normal_tongued_sax_attacks_are_clean_in_both_engines() {
    use crate::analysis::note::analyze_notes;
    use crate::analysis::onset::{analyze_onset, play_like_ewi, Gesture};
    for id in ["alto-sax", "tenor-sax", "waveguide:alto-sax", "waveguide:tenor-sax"] {
        for note in [52u8, 60, 68] {
            let mut rig = Rig::new(SR);
            assert!(rig.select_id(id));
            let buf = play_like_ewi(&mut rig, SR, note, 80.0, Gesture::Tongue, 0.8);
            let notes = analyze_notes(&buf, SR, 12_000.0);
            let n = notes.iter().max_by_key(|n| n.end - n.start).expect("a note");
            let o = analyze_onset(&buf, SR, n).expect("an onset");
            // The reported click was +9 dB with a 2 ms rise; accented recordings reach +7 dB.
            assert!(o.click_db < 4.0, "{id} {note}: click {o:?}");
            // Per note, with drift: medians are ~2.5 dB (Iowa 2.4); hard accents reach 7 dB.
            assert!(o.overshoot_db < 5.5, "{id} {note}: accent {o:?}");
            assert!(o.rise_ms >= 8.0, "{id} {note}: too abrupt {o:?}");
        }
    }
}

#[test]
fn dw_spectral_instruments_are_expressive_bounded_and_clean() {
    for p in DW_SPECTRAL_PROFILES {
        assert!(p.id.starts_with("dw-"));
        let mut idle = SpectralInstrument::new(SR, p);
        idle.midi(0xb0, 2, 127);
        assert!(peak(&render(&mut idle, 0.1)) < 1e-6, "{} sounds without a note", p.id);

        for note in [40u8, p.ref_note as u8, 84] {
            let mut inst = start(p, note, 115, true);
            let mut l = vec![0.0; (0.35 * SR) as usize];
            let mut r = vec![0.0; l.len()];
            inst.render_stereo(&mut l, &mut r);
            assert!(l.iter().chain(&r).all(|s| s.is_finite()), "{} note {note} non-finite", p.id);
            assert!(peak(&l).max(peak(&r)) <= 0.901, "{} note {note} exceeded limiter", p.id);
            assert!(rms(&l[l.len() / 2..]) > 0.02, "{} note {note} too quiet", p.id);
        }

        // Dynamic & timbral expressiveness: louder and brighter at ff than pp.
        let soft = harmonics(p, p.ref_note as u8, 35, 12);
        let loud = harmonics(p, p.ref_note as u8, 115, 12);
        assert!(loud[0] > soft[0] * 1.4, "{} weak loudness span", p.id);
        assert!(centroid(&loud) > centroid(&soft) * 1.08, "{} does not brighten with breath", p.id);

        // Clean release to exact silence.
        let mut inst = start(p, p.ref_note as u8, 100, true);
        render(&mut inst, 0.25);
        inst.midi(0x80, p.ref_note as u8, 0);
        inst.midi(0xb0, 2, 0);
        let tail = render(&mut inst, 5.0);
        assert_eq!(peak(&tail[tail.len() - 512..]), 0.0, "{} left residue", p.id);
    }
}

#[test]
fn rig_selects_instruments_across_all_engines_and_switches_without_clicks() {
    let mut rig = Rig::new(SR);
    let (mut l, mut r) = (vec![0.0; 12_000], vec![0.0; 12_000]);
    for (sel, expected_engine, expected_inst) in [
        ("dw-lyric-reed", EngineKind::Ewi, "dw-lyric-reed"),
        ("ewi:dw-analog-lead", EngineKind::Ewi, "dw-analog-lead"),
        ("dw-duduk", EngineKind::Spectral, "dw-duduk"),
        ("spectral:dw-solo-cello", EngineKind::Spectral, "dw-solo-cello"),
        ("dw-shakuhachi", EngineKind::Waveguide, "dw-shakuhachi"),
        ("waveguide:dw-bowed-viola", EngineKind::Waveguide, "dw-bowed-viola"),
        ("dw-midnight-sax", EngineKind::Hybrid, "dw-midnight-sax"),
        ("hybrid:dw-alto-cry", EngineKind::Hybrid, "dw-alto-cry"),
    ] {
        assert!(rig.select_id(sel), "failed to select {sel}");
        assert_eq!((rig.engine(), rig.instrument()), (expected_engine, expected_inst));
        let note = ref_note_for_id(expected_inst).unwrap_or(62);
        rig.midi(0xb0, 2, 100);
        rig.midi(0x90, note, 100);
        rig.render_stereo(&mut l, &mut r);
        assert!(rms(&l[6000..]) > 0.015, "{sel} silent");
    }

    // Wildly switching engines mid-note while a sample is far from zero must decay smoothly
    // rather than stepping discontinuously to zero on sample 0 of the next callback!
    assert!(rig.select_id("dw-lyric-reed"));
    rig.midi(0xb0, 2, 120);
    rig.midi(0x90, 64, 100);
    let (mut a_l, mut a_r) = (vec![0.0; 256], vec![0.0; 256]);
    for _ in 0..20 {
        rig.render_stereo(&mut a_l, &mut a_r);
        if a_l.last().unwrap().abs() > 0.15 {
            break;
        }
    }
    let prev = *a_l.last().unwrap();
    assert!(prev.abs() > 0.05);
    assert!(rig.select_id("dw-midnight-sax"));
    let (mut b_l, mut b_r) = (vec![0.0; 64], vec![0.0; 64]);
    rig.render_stereo(&mut b_l, &mut b_r);
    assert!((b_l[0] - prev).abs() < 0.02, "wild switch stepped discontinuously from {prev:.4} to {:.4}", b_l[0]);
}

/// A phrase with a slur, bend, glide and release, as `(frame, message)` on the 16-frame grid.
fn chunk_phrase() -> Vec<(usize, [u8; 3])> {
    [
        (0, [0xb0, 2, 70]),
        (32, [0x90, 62, 100]),
        (1600, [0xb0, 2, 100]),
        (3200, [0x90, 67, 100]),
        (3216, [0x80, 62, 0]),
        (4800, [0xe0, 0, 80]),
        (6400, [0xb0, 5, 70]),
        (6416, [0x90, 79, 100]),
        (8000, [0x80, 79, 0]),
        (8000, [0x80, 67, 0]),
        (8016, [0xb0, 2, 0]),
    ]
    .to_vec()
}

/// A synth in which every part has something to do.
fn full_synth() -> SynthProfile {
    use synth::{Filter, Kind, Layer};
    let mut p = SynthProfile { drive_db: 6.0, chorus_mix: 0.3, delay_mix: 0.3, hall_mix: 0.3, ..SynthProfile::INIT };
    let wave = Layer { sync_semitones: 7.0, voices: 3, detune_cents: 12.0, spread: 1.0, ..p.layers[0] };
    p.layers[1] = Layer { filter: Filter::BandPass, ..wave };
    p.layers[2] = Layer { kind: Kind::Glow, fm_index: 3.0, ..wave };
    p.layers[3] = Layer { kind: Kind::Noise, level: 0.1, ..wave };
    p
}

/// Renders the phrase in the sizes `chunk` gives, splitting only where a message is due.
fn render_in_chunks(rate: f32, id: &str, mut chunk: impl FnMut() -> usize) -> Vec<u32> {
    let mut rig = Rig::new(rate);
    if id == "synth" {
        rig.override_model(Model::Synth(Box::new(full_synth())));
    } else {
        assert!(rig.select_id(id));
    }
    let events = chunk_phrase();
    let (mut next, mut pos) = (0, 0);
    let mut out = Vec::new();
    while pos < 9600 {
        while next < events.len() && events[next].0 <= pos {
            let [s, a, b] = events[next].1;
            rig.midi(s, a, b);
            next += 1;
        }
        let due = events.get(next).map_or(9600, |e| e.0);
        let n = chunk().clamp(1, due - pos);
        let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
        rig.render_stereo(&mut l, &mut r);
        out.extend(l.iter().zip(&r).flat_map(|(l, r)| [l.to_bits(), r.to_bits()]));
        pos += n;
    }
    out
}

#[test]
fn audio_does_not_depend_on_how_time_is_sliced() {
    for rate in [44_100.0, 48_000.0] {
        for id in ["clarinet", "waveguide:clarinet", "hybrid:dw-midnight-sax", "dw-lyric-reed", "synth"] {
            let aligned = render_in_chunks(rate, id, || 16);
            assert!(aligned.iter().any(|&s| f32::from_bits(s).abs() > 0.01), "{id} is silent");
            for size in [1, 63, 127, 441, 4096] {
                assert_eq!(render_in_chunks(rate, id, || size), aligned, "{id} at {rate} in chunks of {size}");
            }
            let mut seed = 1u32;
            let irregular = render_in_chunks(rate, id, || {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                1 + (seed >> 16) as usize % 300
            });
            assert_eq!(irregular, aligned, "{id} at {rate} in irregular chunks");
        }
    }
}
