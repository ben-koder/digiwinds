//! Waveguide behaviour tests: playability (in tune, on the intended regime, no dropouts) and the
//! acoustic cues from the literature that should emerge from the physics rather than be written in.

use super::*;
use crate::analysis::note::{measure, noise_swing_db, rms, to_db, yin};
use crate::instrument::Instrument;
use crate::perform::bend_add_message;

const SR: f32 = 48_000.0;

/// Test copy without drift or room, so pitch and spectrum are exact.
fn steady(p: &WgProfile) -> WgProfile {
    WgProfile { jitter_cents: 0.0, jitter_pressure: 0.0, room: 0.0, ..*p }
}

fn render(inst: &mut WaveguideInstrument, seconds: f32) -> Vec<f32> {
    let mut out = vec![0.0; (seconds * SR) as usize];
    inst.render(&mut out);
    out
}

fn play(p: &WgProfile, note: u8, breath: u8) -> WaveguideInstrument {
    let mut inst = WaveguideInstrument::new(SR, &steady(p));
    inst.midi(0xb0, 2, breath);
    render(&mut inst, 0.01);
    inst.midi(0x90, note, 100);
    inst
}

/// Pitch error of a sounding note; `None` when it is not sounding (YIN finds a "pitch" in
/// breath noise too, so a level floor comes first).
fn cents(buf: &[f32], note: u8) -> Option<f32> {
    if rms(buf) < MIN_SOUNDING {
        return None;
    }
    yin(buf, SR).map(|f| 1200.0 * (f / midi_hz(note as f32)).log2())
}

/// −40 dBFS: every instrument is normalized to about −16 dBFS at full breath.
const MIN_SOUNDING: f32 = 0.01;

fn peak(buf: &[f32]) -> f32 {
    buf.iter().fold(0.0f32, |p, s| p.max(s.abs()))
}

#[test]
fn every_instrument_is_silent_without_a_note_and_bounded_everywhere() {
    for p in WG_PROFILES {
        let mut idle = WaveguideInstrument::new(SR, p);
        idle.midi(0xb0, 2, 127);
        assert!(peak(&render(&mut idle, 0.1)) < 1e-6, "{} sounds without a note", p.name);
        // The EWI plays far outside every instrument's range; the model must stay sane there.
        for note in (30..=105).step_by(15) {
            let mut inst = play(p, note, 127);
            inst.midi(0xe0, 0x7f, 0x7f);
            let out = render(&mut inst, 0.3);
            assert!(out.iter().all(|s| s.is_finite()), "{} note {note} not finite", p.name);
            assert!(peak(&out) <= 0.9 + 1e-3, "{} note {note} exceeds the limiter", p.name);
        }
    }
}

#[test]
fn notes_speak_in_tune_on_the_fundamental_across_the_range() {
    for p in WG_PROFILES {
        for note in (p.low_note..=p.high_note).step_by(5) {
            let mut inst = play(p, note, 80);
            render(&mut inst, 0.35);
            let tail = render(&mut inst, 0.15);
            let c = cents(&tail, note);
            assert!(c.is_some_and(|c| c.abs() < 25.0), "{} note {note}: {c:?} cents", p.name);
        }
    }
}

#[test]
fn clarinet_chalumeau_has_weak_even_harmonics() {
    let mut inst = play(&WG_CLARINET, 52, 80);
    render(&mut inst, 0.35);
    let s = measure(&render(&mut inst, 0.3), SR, midi_hz(52.0), 4000.0);
    let (h2, h3) = (s.harmonics[1], s.harmonics[2]);
    assert!(20.0 * (h3 / h2).log10() > 10.0, "H3/H2 only {:.1} dB", 20.0 * (h3 / h2).log10());
}

#[test]
fn brightness_rises_with_breath() {
    // Worman's rule is not written into the waveguides; it has to come out of the valve.
    for p in [&WG_ALTO_SAX, &WG_CLARINET, &WG_TRUMPET, &WG_OBOE, &WG_BASSOON] {
        let note = ((p.low_note as u16 + p.high_note as u16) / 2) as u8;
        let centroid = |breath| {
            let mut inst = play(p, note, breath);
            render(&mut inst, 0.35);
            measure(&render(&mut inst, 0.25), SR, midi_hz(note as f32), 8000.0).centroid()
        };
        let (soft, loud) = (centroid(30), centroid(127));
        assert!(loud > soft * 1.05, "{}: centroid {soft:.2} → {loud:.2}", p.name);
    }
}

#[test]
fn louder_breath_is_louder() {
    for p in WG_PROFILES {
        let level = |breath| {
            let mut inst = play(p, p.ref_note as u8, breath);
            render(&mut inst, 0.35);
            rms(&render(&mut inst, 0.2))
        };
        let (soft, loud) = (level(30), level(127));
        assert!(loud > soft * 1.6, "{}: {soft:.4} → {loud:.4}", p.name);
    }
}

#[test]
fn legato_steps_and_leaps_never_drop_out_and_land_in_tune() {
    for p in WG_PROFILES {
        let base = p.ref_note as u8;
        let mut inst = play(p, base, 90);
        render(&mut inst, 0.3);
        let mut prev = base;
        for step in [2i16, 5, -7, 12, -12] {
            let next = (prev as i16 + step) as u8;
            // The EWI slurs: new note-on, then the old note-off.
            inst.midi(0x90, next, 100);
            inst.midi(0x80, prev, 0);
            let out = render(&mut inst, 0.3);
            let worst = out.chunks((SR * 0.01) as usize).map(rms).fold(f32::INFINITY, f32::min);
            assert!(worst > 1e-3, "{} slur {prev}→{next} dropped out ({worst})", p.name);
            let c = cents(&out[out.len() / 2..], next);
            assert!(c.is_some_and(|c| c.abs() < 25.0), "{} slur {prev}→{next}: {c:?} cents", p.name);
            prev = next;
        }
    }
}

#[test]
fn horn_notes_below_the_open_tube_lengthen_it() {
    // B♭ side: B♭2 open on the 2nd partial; F2 and B1 on tubes its valves do not reach.
    for (note, bore, partial) in [(46, 34.0, 2.0), (41, 29.0, 2.0), (35, 23.0, 2.0), (77, 34.0, 12.0)] {
        let (found, k) = brass_fingering(note as f32, WG_FRENCH_HORN.pedal_note, WG_FRENCH_HORN.max_partial);
        assert!((found - bore).abs() < 0.3 && k == partial, "note {note}: bore {found}, partial {k}");
    }
}

#[test]
fn brass_fingering_follows_the_trumpet_chart() {
    let pedal = WG_TRUMPET.pedal_note;
    // (sounding note, valves down in semitones, partial): B♭3 open 2nd, E4 valve 2 on the 3rd,
    // F4 open 3rd, E3 1-2-3 on the 2nd, B♭4 open 4th, D5 open 5th, A4 valve 2 on the 4th.
    for (note, valves, partial) in [(58, 0, 2), (64, 1, 3), (65, 0, 3), (52, 6, 2), (70, 0, 4), (74, 0, 5), (69, 1, 4)]
    {
        let (bore, k) = brass_fingering(note as f32, pedal, WG_TRUMPET.max_partial);
        assert_eq!(k, partial as f32, "note {note}");
        // The bore is tuned to the note exactly: harmonic partials sit a few cents off the tempered valve.
        assert!((bore - (pedal - valves as f32)).abs() < 0.2, "note {note}: bore {bore}");
    }
}

#[test]
fn reset_silences_and_switching_profile_keeps_working() {
    let mut inst = play(&WG_ALTO_SAX, 60, 100);
    render(&mut inst, 0.2);
    Instrument::reset(&mut inst);
    assert!(peak(&render(&mut inst, 0.05)) < 1e-6);
    inst.set_profile(&steady(&WG_FLUTE));
    inst.midi(0xb0, 2, 90);
    inst.midi(0x90, 72, 100);
    render(&mut inst, 0.4);
    let c = cents(&render(&mut inst, 0.15), 72);
    assert!(c.is_some_and(|c| c.abs() < 25.0), "flute after switch: {c:?}");
}

/// The regime guard: at every tonguing speed, every conical single- or double-reed note settles
/// on its fundamental, not the octave or twelfth the conical bore also supports, and low notes on
/// oboe and bassoon carry their characteristic H2/H3 > H1 vocalic formant peak.
#[test]
fn saxes_never_crack_to_the_octave_at_any_tonguing() {
    use crate::analysis::note::analyze_notes;
    use crate::analysis::onset::{play_like_ewi, Gesture};
    for p in [&WG_ALTO_SAX, &WG_TENOR_SAX, &WG_OBOE, &WG_BASSOON] {
        for note in (p.low_note..=p.low_note + 14).step_by(2) {
            for (breath, gesture) in
                [(40.0, Gesture::Breath(60.0)), (80.0, Gesture::Tongue), (120.0, Gesture::Accent(0.2))]
            {
                let mut inst = WaveguideInstrument::new(SR, &steady(p));
                let buf = play_like_ewi(&mut inst, SR, note, breath, gesture, 0.6);
                let notes = analyze_notes(&buf, SR, 12_000.0);
                let n = notes.iter().max_by_key(|n| n.end - n.start).unwrap_or_else(|| {
                    let mid = &buf[buf.len() / 4..buf.len() / 2];
                    let f = yin(mid, SR);
                    let ntr = f.map(|f0| measure(mid, SR, f0, 12_000.0).noise_to_tone_db());
                    panic!(
                        "{} {note} at {breath} {gesture:?}: no note segmented (rms={:.4}, yin={f:?}, ntr={ntr:?})",
                        p.name,
                        rms(mid)
                    );
                });
                assert!(
                    (n.pitch - note as f32).abs() < 0.5,
                    "{} {note} at {breath} {gesture:?} sounds {}",
                    p.name,
                    n.pitch
                );
            }
        }
    }
    for (p, note) in [(&WG_OBOE, 62u8), (&WG_BASSOON, 48u8)] {
        let mut inst = play(p, note, 85);
        render(&mut inst, 0.35);
        let s = measure(&render(&mut inst, 0.25), SR, midi_hz(note as f32), 6000.0);
        let top_upper = s.harmonics[1].max(s.harmonics[2]);
        assert!(
            top_upper > s.harmonics[0],
            "{} note {note}: H2/H3 {:.4} <= H1 {:.4}",
            p.name,
            top_upper,
            s.harmonics[0]
        );
    }
}

/// Brass v2 (mouthpiece cup, damped self-sustained lips): a normal tongued trumpet attack locks
/// quickly, with less of a surge than the first version (+6 to +10 dB; recorded attacks have none), and
/// sustains on the lips alone once started (`seed` and `buzz` 0: neither the buzz nor the regime guard helps).
#[test]
fn trumpet_attacks_lock_quickly() {
    use crate::analysis::note::analyze_notes;
    use crate::analysis::onset::{analyze_onset, play_like_ewi, Gesture};
    for note in [58u8, 65, 70, 77] {
        let mut inst = WaveguideInstrument::new(SR, &steady(&WG_TRUMPET));
        let buf = play_like_ewi(&mut inst, SR, note, 80.0, Gesture::Tongue, 0.8);
        let notes = analyze_notes(&buf, SR, 12_000.0);
        let n = notes.iter().max_by_key(|n| n.end - n.start).expect("a note");
        assert!((n.pitch - note as f32).abs() < 0.3, "{note} sounds {}", n.pitch);
        let o = analyze_onset(&buf, SR, n).expect("an onset");
        // High partials lock in 20–45 ms; low B♭3 (233 Hz)
        // may take longer (Iowa MIS mf median: 112 ms).
        assert!((15.0..90.0).contains(&o.rise_ms), "{note}: {o:?}");
        assert!(o.surge_db < 3.5, "{note}: {o:?}");
    }
    // Low register (E3–G4) self-oscillates from turbulence alone without buzz or guard.
    let unseeded = WgProfile { seed: 0.0, buzz: 0.0, ..steady(&WG_TRUMPET) };
    for note in [52u8, 55, 58, 61, 64] {
        let mut inst = play(&unseeded, note, 80);
        // From breath noise alone the lowest note takes 0.8 s.
        render(&mut inst, 1.2);
        let tail = render(&mut inst, 0.2);
        let c = cents(&tail, note);
        assert!(c.is_some_and(|c| c.abs() < 25.0), "unseeded low trumpet {note}: {c:?} cents");
        let spec = measure(&tail, SR, midi_hz(note as f32), 4000.0);
        assert!(spec.harmonics[0] > 0.002, "unseeded low trumpet {note} weak H1: {}", spec.harmonics[0]);
    }
}

/// The steepening of loud waves was once counted in samples of the device: at 96 kHz a third of the
/// notes were late or out of tune, and duller.
#[test]
fn brass_plays_the_same_at_every_sample_rate() {
    let centroid = |p: &WgProfile, sr: f32, note: u8| {
        let mut inst = WaveguideInstrument::new(sr, &steady(p));
        inst.perf.midi(0xb0, 2, 120);
        inst.perf.midi(0x90, note, 100);
        let mut out = vec![0.0; (0.8 * sr) as usize];
        inst.render(&mut out);
        let tail = &out[(0.5 * sr) as usize..];
        let hz = yin(tail, sr).expect("a pitch");
        let cents = 1200.0 * (hz / midi_hz(note as f32)).log2();
        assert!(cents.abs() < 25.0, "{} {note} at {sr} Hz: {cents} cents", p.name);
        let harmonics = measure(tail, sr, hz, 10_000.0).harmonics;
        let power = |k: usize| harmonics[k] * harmonics[k];
        (0..harmonics.len()).map(|k| power(k) * (k + 1) as f32).sum::<f32>()
            / (0..harmonics.len()).map(power).sum::<f32>()
    };
    for (p, notes) in [(&WG_TRUMPET, [55u8, 67, 79]), (&WG_FRENCH_HORN, [40, 55, 70])] {
        for note in notes {
            let at_48 = centroid(p, 48_000.0, note);
            for sr in [44_100.0, 96_000.0] {
                let there = centroid(p, sr, note);
                assert!((there / at_48 - 1.0).abs() < 0.1, "{} {note} at {sr} Hz: {there} for {at_48}", p.name);
            }
        }
    }
}

/// The tube at twice the device's rate is the same instrument, with less folded back: it sounds as at a
/// faster device, whatever was played before the change, and its noise is as loud.
#[test]
fn the_double_rate_changes_only_what_is_folded_back() {
    let play = |inst: &mut WaveguideInstrument, note: u8| {
        inst.perf.midi(0xb0, 2, 110);
        inst.perf.midi(0x90, note, 100);
        let mut out = vec![0.0; (0.8 * SR) as usize];
        inst.render(&mut out);
        out.split_off((0.5 * SR) as usize)
    };
    for (p, note) in [(&WG_TRUMPET, 67), (&WG_FRENCH_HORN, 55), (&WG_CLARINET, 60), (&WG_FLUTE, 72)] {
        let doubled = WgProfile { double_rate: true, ..steady(p) };
        let plain = play(&mut WaveguideInstrument::new(SR, &steady(p)), note);
        let twice = play(&mut WaveguideInstrument::new(SR, &doubled), note);
        let mut changed = WaveguideInstrument::new(SR, &steady(p));
        play(&mut changed, note);
        changed.set_profile(&doubled);
        changed.reset();
        let changed = play(&mut changed, note);
        let level = |x: &[f32]| 10.0 * (x.iter().map(|x| x * x).sum::<f32>() / x.len() as f32).log10();
        let hz = [&plain, &twice, &changed].map(|x| yin(x, SR).expect("a pitch"));
        for (x, hz_there) in [(&twice, hz[1]), (&changed, hz[2])] {
            let cents = 1200.0 * (hz_there / hz[0]).log2();
            assert!(cents.abs() < 10.0, "{}: {cents} cents", p.name);
            let db = level(x) - level(&plain);
            assert!(db.abs() < 1.5, "{}: {db} dB", p.name);
        }
    }
}

/// Held notes, swells, slurs and quick tonguing over the whole range. Every note is played: lips that can
/// vibrate in two ways, several dB apart, may change between them from one semitone to the next.
#[test]
fn brass_stays_on_its_notes() {
    use crate::analysis::scan_stability;
    for p in [&WG_TRUMPET, &WG_FRENCH_HORN] {
        let s = scan_stability(|| WaveguideInstrument::new(SR, p), p.low_note, p.high_note, 1);
        assert!(s.score() < 3.0, "{}: {:?}", p.name, s.tallies());
        assert!(s.steps.share() < 0.02, "{}: {:?}", p.name, s.tallies());
        assert_eq!(s.shifts.failed, 0, "{}: {:?}", p.name, s.tallies());
        assert_eq!(s.wrong.failed, 0, "{}: {:?}", p.name, s.held);
        assert!(s.slurs.share() < 0.06, "{}: {:?}", p.name, s.missed_slurs);
    }
}

/// Key changes: a leap switches at once with a clear dip (the old regime decays while the
/// new builds; recordings −8 to −14 dB); a step glides as one tone hole opens with a small
/// dip (−2 to −5 dB). The first waveguide stretched its delay instead: 7–15 ms glides, −1 dB.
#[test]
fn leaps_switch_with_a_dip_and_steps_glide_gently() {
    use crate::analysis::instrument_slur;
    for p in [&WG_ALTO_SAX, &WG_CLARINET] {
        let base = p.ref_note as u8;
        let leap =
            instrument_slur(&mut WaveguideInstrument::new(SR, &steady(p)), base, base + 7, 90).expect("leap measured");
        assert!(!leap.articulated && leap.glide_ms <= 5.0, "{} leap {leap:?}", p.name);
        assert!((-18.0..-4.0).contains(&leap.dip_db), "{} leap {leap:?}", p.name);
        let step =
            instrument_slur(&mut WaveguideInstrument::new(SR, &steady(p)), base, base + 2, 90).expect("step measured");
        assert!(!step.articulated && (5.0..30.0).contains(&step.glide_ms), "{} step {step:?}", p.name);
        assert!((-7.0..-0.5).contains(&step.dip_db), "{} step {step:?}", p.name);
        // Upper-register leaps make ~3× as many round trips during `leap_ms`; without register
        // scaling of the per-trip loss they extinguished below −20 dB.
        let top = p.high_note - 1;
        let high_leap = instrument_slur(&mut WaveguideInstrument::new(SR, &steady(p)), top - 4, top, 90)
            .expect("upper leap measured");
        assert!(!high_leap.articulated, "{} upper leap {high_leap:?}", p.name);
        // Real EWI B↔C cross-fingering: a ~35 ms passing note 2 st below before landing +3 st up.
        let mut inst = play(p, top - 1, 100);
        let steady_rms = {
            render(&mut inst, 0.25);
            rms(&render(&mut inst, 0.1))
        };
        inst.midi(0x90, top - 3, 100);
        inst.midi(0x80, top - 1, 0);
        let a = render(&mut inst, 0.035);
        inst.midi(0x90, top, 100);
        inst.midi(0x80, top - 3, 0);
        let b = render(&mut inst, 0.25);
        let worst_db = a
            .iter()
            .chain(&b)
            .copied()
            .collect::<Vec<_>>()
            .chunks((SR * 0.01) as usize)
            .map(|c| 20.0 * (rms(c) / steady_rms).log10())
            .fold(f32::INFINITY, f32::min);
        assert!(worst_db > -18.0, "{} cross-fingering dropped to {worst_db:.1} dB", p.name);
        assert!(cents(&b[b.len() / 2..], top).is_some_and(|c| c.abs() < 25.0), "{} cross-fingering off pitch", p.name);
    }
}

#[test]
fn dw_waveguide_instruments_speak_in_tune_brighten_and_slur_cleanly() {
    for p in DW_WG_PROFILES {
        assert!(p.id.starts_with("dw-"));
        let mut idle = WaveguideInstrument::new(SR, p);
        idle.midi(0xb0, 2, 127);
        assert!(peak(&render(&mut idle, 0.1)) < 1e-6, "{} sounds without a note", p.id);

        // Every note across the range speaks in tune on the fundamental.
        for note in (p.low_note..=p.high_note).step_by(5) {
            let mut inst = WaveguideInstrument::new(SR, &WgProfile { breath_pitch_cents: 0.0, ..steady(p) });
            inst.midi(0xb0, 2, 80);
            render(&mut inst, 0.01);
            inst.midi(0x90, note, 100);
            render(&mut inst, 0.40);
            let tail = render(&mut inst, 0.18);
            let c = cents(&tail, note);
            assert!(c.is_some_and(|c| c.abs() < 25.0), "{} note {note}: {c:?} cents", p.id);
        }

        // Dynamic growth & legato stability.
        let level_at = |breath: u8| {
            let mut inst = play(p, p.ref_note as u8, breath);
            render(&mut inst, 0.35);
            rms(&render(&mut inst, 0.2))
        };
        assert!(level_at(120) > level_at(35) * 1.35, "{} weak breath dynamics", p.id);

        let base = p.ref_note as u8;
        let mut inst = play(p, base, 90);
        render(&mut inst, 0.3);
        let mut prev = base;
        for step in [2i16, 5, -7] {
            let next = (prev as i16 + step) as u8;
            inst.midi(0x90, next, 100);
            inst.midi(0x80, prev, 0);
            let out = render(&mut inst, 0.3);
            let worst = out.chunks((SR * 0.01) as usize).map(rms).fold(f32::INFINITY, f32::min);
            assert!(worst > 5e-4, "{} slur {prev}→{next} dropped out ({worst})", p.id);
            prev = next;
        }
    }

    // Stopped-pipe panpipe physics check: closed far end cancels even harmonics (H3 >> H2).
    let mut siku = play(&DW_WG_PANPIPE, 67, 85);
    render(&mut siku, 0.35);
    let spec = measure(&render(&mut siku, 0.25), SR, midi_hz(67.0), 6000.0);
    assert!(20.0 * (spec.harmonics[2] / spec.harmonics[1].max(1e-9)).log10() > 20.0, "panpipe should be odd-harmonic");

    // Bowed string physics check: Helmholtz sawtooth brightens with bow pressure/velocity.
    let bow_centroid = |breath: u8| {
        let mut v = play(&DW_WG_BOWED_VIOLA, 54, breath);
        render(&mut v, 0.4);
        measure(&render(&mut v, 0.25), SR, midi_hz(54.0), 8000.0).centroid()
    };
    assert!(bow_centroid(120) > bow_centroid(40) * 1.10, "bowed viola should brighten with breath");
}

#[test]
fn even_harmonics_are_balanced_by_register_and_the_odd_ones_stay() {
    let p = WgProfile { jitter_cents: 0.0, jitter_pressure: 0.0, room: 0.0, turbulence: 0.0, air: 0.0, ..WG_ALTO_SAX };
    let play = |p: &WgProfile, sr: f32, note: u8| {
        let mut inst = WaveguideInstrument::new(sr, p);
        inst.midi(0xb0, 2, 60);
        inst.midi(0x90, note, 100);
        let mut x = vec![0.0; (0.8 * sr) as usize];
        inst.render(&mut x);
        crate::analysis::note::measure(&x[(0.5 * sr) as usize..], sr, midi_hz(f32::from(note)), 6000.0)
    };
    for even_second in [false, true] {
        let changed = WgProfile { even_low_db: -9.0, even_high_db: 6.0, even_second, ..p };
        for sr in [44_100.0, 48_000.0, 96_000.0] {
            for (note, wanted) in [(56, -9.0), (70, 6.0)] {
                let (before, after) = (play(&p, sr, note), play(&changed, sr, note));
                for k in 1..=6 {
                    let db = 20.0 * (after.harmonics[k - 1] / before.harmonics[k - 1]).log10();
                    let said = 20.0 * changed.harmonic_gain(f32::from(note), k).log10();
                    assert!((db - said).abs() < 0.7, "{sr} Hz, note {note}, harmonic {k}: {db:+.1}, not {said:+.1} dB");
                    match k {
                        2 => assert!((said - wanted).abs() < 0.1),
                        4 | 6 if even_second => assert!(said.abs() < 0.4 * wanted.abs()),
                        4 | 6 => assert!((said - wanted).abs() < 0.1),
                        _ => assert_eq!(said, 0.0),
                    }
                }
            }
        }
    }
}

#[test]
fn the_register_hole_lifts_a_note_a_twelfth_and_lets_it_fall_back() {
    let quiet = WgProfile { jitter_cents: 0.0, jitter_pressure: 0.0, room: 0.0, ..WG_CLARINET };
    for sr in [44_100.0, 48_000.0, 96_000.0] {
        // From the first note's tube to one three times as long, and back, on one breath.
        for low in [50, 56, 62] {
            let mut inst = WaveguideInstrument::new(sr, &WgProfile { vent: 0.25, ..quiet });
            inst.midi(0xb0, 2, 90);
            let mut last = None;
            for note in [low, low + 19, low] {
                inst.midi(0x90, note, 100);
                if let Some(last) = last.replace(note) {
                    inst.midi(0x80, last, 0);
                }
                let mut x = vec![0.0; (0.5 * sr) as usize];
                inst.render(&mut x);
                let f = yin(&x[(0.3 * sr) as usize..], sr).expect("a note");
                let cents = 1200.0 * (f / midi_hz(f32::from(note))).log2();
                assert!(cents.abs() < 30.0, "{sr} Hz, {low}: note {note} is off by {cents:+.0} cents");
            }
        }
    }
}

#[test]
fn only_a_cylinder_with_a_reed_has_a_register_hole() {
    assert!(WgProfile { vent: 0.2, ..WG_CLARINET }.vented());
    assert!(!WG_CLARINET.vented());
    for p in all_wg_profiles().filter(|p| p.apex_hz > 0.0 || p.exciter != Exciter::Reed) {
        assert!(!WgProfile { vent: 0.2, ..*p }.vented(), "{}", p.id);
    }
}

#[test]
fn limited_wavering_keeps_its_size_and_loses_its_fast_parts() {
    // The size of the wavering, and of its steps from one control block to the next.
    let waver = |drift_hz: f32| {
        let mut inst = WaveguideInstrument::new(SR, &WgProfile { drift_hz, ..WG_TRUMPET });
        let x: Vec<f32> = (0..200_000).map(|_| inst.drift(BLOCK as f32 / SR).0).collect();
        let size = |v: &mut dyn Iterator<Item = f32>| (v.map(|x| x * x).sum::<f32>() / x.len() as f32).sqrt();
        (size(&mut x.iter().copied()), size(&mut x.windows(2).map(|w| w[1] - w[0])))
    };
    let ((size, step), (limited, limited_step)) = (waver(0.0), waver(20.0));
    assert!((limited / size - 1.0).abs() < 0.15, "{size} -> {limited}");
    assert!(limited_step < 0.2 * step, "{step} -> {limited_step}");
}

/// Level (dB) and pitch error (cents) of a note once it has settled.
fn settled(p: &WgProfile, sr: f32, note: u8, breath: u8) -> (f32, f32) {
    let mut inst = WaveguideInstrument::new(sr, &steady(p));
    inst.midi(0xb0, 2, breath);
    inst.midi(0x90, note, 100);
    let mut x = vec![0.0; (1.2 * sr) as usize];
    inst.render(&mut x);
    let tail = &x[(0.9 * sr) as usize..];
    let cents = yin(tail, sr).map_or(f32::NAN, |f| 1200.0 * (f / midi_hz(f32::from(note))).log2());
    (to_db(rms(tail)), cents)
}

#[test]
fn the_clarinets_upper_notes_speak_softly_and_in_tune() {
    for sr in [44_100.0, 48_000.0, 96_000.0] {
        for note in [62, 69, 75, 81, 89] {
            let [(soft, a), (medium, b), (loud, _)] =
                [14, 40, 90].map(|breath| settled(&WG_CLARINET, sr, note, breath));
            assert!(soft > -38.0, "{sr} Hz, note {note}: {soft:.0} dB when blown softly");
            assert!(soft + 1.0 < medium && medium + 1.0 < loud, "{sr} Hz, note {note}: {soft} {medium} {loud} dB");
            assert!(a.abs() < 10.0 && b.abs() < 10.0, "{sr} Hz, note {note}: {a:+.0} and {b:+.0} cents");
        }
    }
    // One pressure for all notes leaves this one silent.
    let (same, _) = settled(&WgProfile { speak: 0.0, ..WG_CLARINET }, SR, 75, 14);
    assert!(same < -55.0, "{same}");
}

#[test]
fn a_note_too_soft_to_sound_by_itself_is_held_steadily() {
    for (p, note, breath) in [(&WG_TENOR_SAX, 74, 27), (&WG_ALTO_SAX, 76, 20), (&WG_OBOE, 88, 8), (&WG_BASSOON, 73, 8)]
    {
        let mut inst = play(p, note, breath);
        render(&mut inst, 0.8);
        let levels: Vec<f32> = (0..30).map(|_| to_db(rms(&render(&mut inst, 0.04)))).collect();
        let (low, high) = levels.iter().fold((0.0f32, -200.0f32), |(l, h), &x| (l.min(x), h.max(x)));
        assert!(low > -56.0 && high - low < 3.0, "{} note {note}: {low:.0} to {high:.0} dB", p.name);
    }
}

#[test]
fn a_soft_clarinet_note_answers_the_tongue() {
    for (breath, limit) in [(14, 0.14), (25, 0.11), (45, 0.11)] {
        for note in [52, 62, 69, 75, 84] {
            let mut inst = play(&WG_CLARINET, note, breath);
            let levels: Vec<f32> = (0..100).map(|_| to_db(rms(&render(&mut inst, 0.02)))).collect();
            let steady = levels[99];
            let reached = 0.02 * (1 + levels.iter().position(|&l| l > steady - 6.0).unwrap()) as f32;
            let loudest = levels.iter().fold(-200.0f32, |a, &b| a.max(b));
            assert!(reached <= limit + 1e-3, "breath {breath}, note {note}: {reached:.2} s");
            assert!(loudest < steady + 2.0, "breath {breath}, note {note}: {:.1} dB too loud", loudest - steady);
        }
    }
}

#[test]
fn an_embouchure_that_opens_for_soft_notes_needs_no_help_to_hold_them() {
    // Started with help, which is then taken away.
    let kept = |speak: f32, note: u8| {
        let mut inst = play(&WgProfile { speak, ..WG_ALTO_SAX }, note, 25);
        render(&mut inst, 0.4);
        inst.stop_helping();
        render(&mut inst, 0.4);
        let tail = render(&mut inst, 0.2);
        to_db(rms(&tail)) > -45.0
            && yin(&tail, SR).is_some_and(|f| (12.0 * (f / midi_hz(f32::from(note))).log2()).abs() < 0.5)
    };
    let high = [74, 76, 78, 80];
    assert!(high.iter().all(|&n| kept(0.05, n)));
    assert!(high.iter().all(|&n| !kept(0.0, n)), "the factory sound leans on its helper here");
}

#[test]
fn opening_the_embouchure_for_soft_notes_leaves_loud_ones_alone() {
    for p in [&WG_ALTO_SAX, &WG_OBOE] {
        for note in [60, 70, 78] {
            let mut same = [0.0, 0.05].map(|speak| play(&WgProfile { speak, ..*p }, note, 127));
            // The breath takes a moment to rise.
            let [a, b] = same.each_mut().map(|i| {
                render(i, 0.8);
                rms(&render(i, 0.2))
            });
            assert!((a / b - 1.0).abs() < 0.02, "{} note {note}: {a} {b}", p.name);
        }
    }
}

/// A bend is no change of keys. When it was taken for one, every step of a vibrato of two cents was a
/// slur with its loss, and soft notes stuttered twice in each turn of it.
#[test]
fn a_slight_vibrato_leaves_the_level_alone() {
    for p in WG_PROFILES {
        let note = (p.low_note + p.high_note) / 2;
        let waver = |cents: f32| {
            let mut inst = play(p, note, 45);
            render(&mut inst, 0.5);
            let levels: Vec<f32> = (0..200)
                .map(|i| {
                    let turn = std::f32::consts::TAU * 5.2 * 0.005 * i as f32;
                    let [status, d1, d2, _] = bend_add_message(cents / 100.0 * turn.sin()).to_le_bytes();
                    inst.midi(status, d1, d2);
                    render(&mut inst, 0.005)
                })
                .collect::<Vec<_>>()
                .chunks(5)
                .map(|c| to_db(rms(&c.concat())))
                .collect();
            let of = |pick: fn(f32, f32) -> f32| levels.iter().copied().reduce(pick).unwrap();
            of(f32::max) - of(f32::min)
        };
        let (held, moved) = (waver(0.0), waver(2.0));
        assert!(moved < held + 1.0, "{}: {held:.1} dB held, {moved:.1} dB with vibrato", p.name);
    }
}

/// Noise that enters behind the reed does not pulse with the tone, and changes nothing else.
#[test]
fn steady_turbulence_is_not_chopped_by_the_reed() {
    for (note, breath) in [(54, 40), (64, 40), (64, 90)] {
        let heard = |turbulence_steady: f32| {
            let mut inst = play(&WgProfile { turbulence_steady, ..WG_CLARINET }, note, breath);
            render(&mut inst, 0.6);
            let x = render(&mut inst, 0.4);
            let hz = midi_hz(f32::from(note));
            let s = measure(&x, SR, hz, 10_000.0);
            (noise_swing_db(&x, SR, hz).unwrap(), s.noise_to_tone_db(), to_db(rms(&x)), cents(&x, note).unwrap())
        };
        let (chopped, steady) = (heard(0.0), heard(0.95));
        assert!(chopped.0 > 10.0 && steady.0 < 6.0, "{note} at {breath}: {:.1} -> {:.1} dB", chopped.0, steady.0);
        assert!((chopped.1 - steady.1).abs() < 2.5, "{note} at {breath}: as much noise");
        assert!(
            (chopped.2 - steady.2).abs() < 0.3 && (chopped.3 - steady.3).abs() < 2.0,
            "{note} at {breath}: same tone"
        );
    }
}
