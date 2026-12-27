//! Render a scripted EWI performance through any instrument to a WAV file, for listening and A/B.
//!
//! `cargo run --release -p digiwinds-core --example phrase -- <id|all> [out.wav]`
//! Ids: ewi (factory display 1), an instrument (spectral: tenor-sax, alto-sax, clarinet, flute,
//! trumpet), or `waveguide:<instrument>`. `all` renders every engine × instrument; waveguide
//! files are named `phrase-wg-<instrument>.wav`.
//!
//! MIDI is generated the way the EWI sends it: CC 2 every 5 ms, note-on when breath crosses
//! the threshold, new note-on before the old note-off on slurs, bite vibrato as pitch bend.
use digiwinds_core::instrument::{
    parse_selection, ref_note_for_id, DW_HYBRID_PROFILES, DW_SPECTRAL_PROFILES, DW_WG_PROFILES, EWI_ID, PROFILES,
};
use digiwinds_core::synth::DW_SYNTH_PRESETS;
use digiwinds_core::{parse_bank, Instrument, Rig};

const SR: u32 = 48_000;
const STEP_S: f32 = 0.005;
const NOTE_THRESHOLD: f32 = 8.0;
const LENGTH_S: f32 = 8.6;

struct Moment {
    note: u8,
    breath: f32,
    bend_cents: f32,
}

/// Breath rising over `attack` seconds from `t0`, falling over `release` before `t1`.
fn arc(t: f32, t0: f32, t1: f32, attack: f32, release: f32) -> f32 {
    if t < t0 || t > t1 {
        return 0.0;
    }
    ((t - t0) / attack).min(1.0).min((t1 - t) / release)
}

fn score(t: f32, base: u8) -> Moment {
    let quiet = Moment { note: base, breath: 0.0, bend_cents: 0.0 };
    if t < 2.1 {
        // Tongued, slurred scale with a crescendo.
        let steps = [0, 2, 4, 5, 7, 9, 11, 12];
        let i = ((t / 0.25) as usize).min(steps.len() - 1);
        let level = 40.0 + 75.0 * (t / 2.0).min(1.0);
        return Moment { note: base + steps[i], breath: level * arc(t, 0.0, 2.1, 0.012, 0.07), ..quiet };
    }
    if (2.3..3.2).contains(&t) {
        // Hard-tongued staccato.
        let k = ((t - 2.3) / 0.22).floor();
        let t0 = 2.3 + k * 0.22;
        return Moment { note: base + 7, breath: 95.0 * arc(t, t0, t0 + 0.14, 0.008, 0.02), ..quiet };
    }
    if (3.4..6.4).contains(&t) {
        // Breath attack, swell, bite vibrato.
        let x = (t - 3.4) / 3.0;
        let swell = 35.0 + 80.0 * (std::f32::consts::PI * x).sin();
        let vib = if x > 0.33 { 30.0 * ((x - 0.33) * 4.0).min(1.0) } else { 0.0 };
        return Moment {
            note: base + 4,
            breath: swell * arc(t, 3.4, 6.4, 0.15, 0.2),
            bend_cents: vib * (std::f32::consts::TAU * 5.5 * t).sin(),
        };
    }
    if (6.6..8.2).contains(&t) {
        // Octave and register slurs.
        let steps = [0, 12, 0, 19];
        let i = (((t - 6.6) / 0.4) as usize).min(3);
        return Moment { note: base + steps[i], breath: 90.0 * arc(t, 6.6, 8.2, 0.015, 0.08), ..quiet };
    }
    quiet
}

fn render(id: &str, out_path: &str) -> Result<(), String> {
    let mut rig = Rig::new(SR as f32);
    let base = if id == EWI_ID {
        let bytes = std::fs::read("testdata/factory/EWI4000_FactoryBank.syx").map_err(|_| "run from the repo root")?;
        let bank = parse_bank(&bytes).map_err(|e| e.to_string())?;
        let patch =
            bank.patches.into_iter().find(|p| p.internal_program.to_display().get() == 1).ok_or("no display 1")?;
        rig.load_patch(patch);
        55
    } else {
        let (_, instrument) = parse_selection(id).ok_or_else(|| format!("unknown instrument {id}"))?;
        let ref_note = instrument.and_then(ref_note_for_id).ok_or_else(|| format!("{id} names no instrument"))?;
        rig.select_id(id);
        ref_note.saturating_sub(7)
    };
    let bend_range_cents = 200.0;
    let mut samples = Vec::with_capacity((LENGTH_S * SR as f32) as usize);
    let mut block = vec![0.0f32; (STEP_S * SR as f32) as usize];
    let mut right = block.clone();
    let (mut sounding, mut last_cc, mut last_bend) = (None::<u8>, 0u8, 8192i32);
    for step in 0..(LENGTH_S / STEP_S) as usize {
        let m = score(step as f32 * STEP_S, base);
        let cc = m.breath.round().clamp(0.0, 127.0) as u8;
        if cc != last_cc {
            rig.midi(0xb0, 2, cc);
            last_cc = cc;
        }
        let bend = (8192.0 + m.bend_cents / bend_range_cents * 8192.0).round().clamp(0.0, 16383.0) as i32;
        if bend != last_bend {
            rig.midi(0xe0, (bend & 0x7f) as u8, (bend >> 7) as u8);
            last_bend = bend;
        }
        let want = (m.breath > NOTE_THRESHOLD).then_some(m.note);
        if want != sounding {
            if let Some(n) = want {
                rig.midi(0x90, n, 100);
            }
            if let Some(n) = sounding {
                rig.midi(0x80, n, 0);
            }
            sounding = want;
        }
        rig.render_stereo(&mut block, &mut right);
        samples.extend(block.iter().zip(&right).flat_map(|(l, r)| [*l, *r]));
    }
    write_wav(out_path, &samples).map_err(|e| e.to_string())?;
    let peak = samples.iter().fold(0.0f32, |p, s| p.max(s.abs()));
    let rms = (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt();
    println!(
        "{id:<20} -> {out_path} ({:.1} s, peak {:.2}, rms {:.1} dBFS)",
        samples.len() as f32 / 2.0 / SR as f32,
        peak,
        20.0 * rms.log10()
    );
    Ok(())
}

fn write_wav(path: &str, samples: &[f32]) -> std::io::Result<()> {
    let data_len = (samples.len() * 2) as u32;
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&SR.to_le_bytes());
    bytes.extend_from_slice(&(SR * 4).to_le_bytes());
    bytes.extend_from_slice(&4u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        bytes.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    std::fs::write(path, bytes)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let id = args.next().unwrap_or_else(|| "all".into());
    let result = if id == "all" {
        let ewi_ew = DW_SYNTH_PRESETS.iter().map(|p| (p.id.to_string(), format!("target/phrase-{}.wav", p.id)));
        let spectral = PROFILES
            .iter()
            .chain(DW_SPECTRAL_PROFILES.iter())
            .map(|p| (p.id.to_string(), format!("target/phrase-{}.wav", p.id)));
        let waveguide =
            PROFILES.iter().map(|p| (format!("waveguide:{}", p.id), format!("target/phrase-wg-{}.wav", p.id))).chain(
                DW_WG_PROFILES
                    .iter()
                    .map(|p| (format!("waveguide:{}", p.id), format!("target/phrase-wg-{}.wav", p.id))),
            );
        std::iter::once((EWI_ID.to_string(), format!("target/phrase-{EWI_ID}.wav")))
            .chain(ewi_ew)
            .chain(spectral)
            .chain(waveguide)
            .try_for_each(|(id, path)| render(&id, &path))
    } else if id == "ew" {
        let ewi_ew = DW_SYNTH_PRESETS.iter().map(|p| (p.id.to_string(), format!("target/phrase-ewi-{}.wav", p.id)));
        let sp_ew = DW_SPECTRAL_PROFILES.iter().map(|p| (p.id.to_string(), format!("target/phrase-sp-{}.wav", p.id)));
        let wg_ew =
            DW_WG_PROFILES.iter().map(|p| (format!("waveguide:{}", p.id), format!("target/phrase-wg-{}.wav", p.id)));
        let hyb_ew =
            DW_HYBRID_PROFILES.iter().map(|p| (format!("hybrid:{}", p.id), format!("target/phrase-hyb-{}.wav", p.id)));
        ewi_ew.chain(sp_ew).chain(wg_ew).chain(hyb_ew).try_for_each(|(id, path)| render(&id, &path))
    } else if id == "hybrid" {
        DW_HYBRID_PROFILES
            .iter()
            .map(|p| (format!("hybrid:{}", p.id), format!("target/phrase-hyb-{}.wav", p.id)))
            .try_for_each(|(id, path)| render(&id, &path))
    } else {
        let name = id.replace("waveguide:", "wg-").replace("hybrid:", "hyb-").replace("ewi:", "ewi-");
        let path = args.next().unwrap_or_else(|| format!("target/phrase-{name}.wav"));
        render(&id, &path)
    };
    if let Err(e) = result {
        eprintln!("phrase: {e}");
        std::process::exit(1);
    }
}
