//! Real-time factor of the EWI emulation across the factory bank, and of every spectral and
//! waveguide instrument.
//! `cargo run --release -p digiwinds-core --example rtf`
use digiwinds_core::instrument::{
    EwiInstrument, HybridInstrument, SpectralInstrument, WaveguideInstrument, DW_HYBRID_PROFILES, DW_SPECTRAL_PROFILES,
    DW_WG_PROFILES, PROFILES, WG_PROFILES,
};
use digiwinds_core::synth::DW_SYNTH_PRESETS;
use digiwinds_core::{parse_bank, Engine, Instrument};
use std::time::Instant;

fn main() {
    let bytes = std::fs::read("testdata/factory/EWI4000_FactoryBank.syx").expect("run from repo root");
    let bank = parse_bank(&bytes).unwrap();
    let sr = 48_000.0;
    let seconds = 2.0;
    let mut out = [0.0f32; 128];
    let start = Instant::now();
    for patch in &bank.patches {
        let mut engine = Engine::new(sr);
        engine.params.octave = true;
        engine.midi(0xb0, 2, 100);
        engine.midi(0x90, 60, 100);
        for block in 0..(sr * seconds / 128.0) as usize {
            if block % 20 == 0 {
                engine.midi(0x90, 60 + (block / 20 % 12) as u8, 100);
            }
            engine.render(patch, &mut out);
        }
    }
    let audio = seconds * bank.patches.len() as f32;
    let cpu = start.elapsed().as_secs_f32();
    println!(
        "rendered {audio:.0}s (octave voice on) in {cpu:.3}s: {:.0}x real time, {:.2}% of one core",
        audio / cpu,
        cpu / audio * 100.0
    );

    let seconds = 20.0;
    let mut out_r = [0.0f32; 128];
    for preset in DW_SYNTH_PRESETS {
        let mut inst = EwiInstrument {
            engine: Engine::new(sr),
            patch: Some(preset.patch.clone()),
            ext: preset.ext,
            preset_id: Some(preset.id),
        };
        let start = Instant::now();
        inst.midi(0xb0, 2, 100);
        for block in 0..(sr * seconds / 128.0) as usize {
            if block % 20 == 0 {
                inst.midi(0x90, 48 + (block / 20 % 24) as u8, 100);
            }
            inst.render_stereo(&mut out, &mut out_r);
        }
        let cpu = start.elapsed().as_secs_f32();
        println!("{:<20} {:.0}x real time, {:.2}% of one core", preset.id, seconds / cpu, cpu / seconds * 100.0);
    }
    for profile in PROFILES.iter().chain(DW_SPECTRAL_PROFILES.iter()) {
        let mut inst = SpectralInstrument::new(sr, profile);
        let start = Instant::now();
        inst.midi(0xb0, 2, 100);
        for block in 0..(sr * seconds / 128.0) as usize {
            if block % 20 == 0 {
                inst.midi(0x90, 48 + (block / 20 % 24) as u8, 100);
            }
            inst.render(&mut out);
        }
        let cpu = start.elapsed().as_secs_f32();
        println!("{:<20} {:.0}x real time, {:.2}% of one core", profile.id, seconds / cpu, cpu / seconds * 100.0);
    }
    for profile in WG_PROFILES.iter().chain(DW_WG_PROFILES.iter()) {
        let mut inst = WaveguideInstrument::new(sr, profile);
        let start = Instant::now();
        inst.midi(0xb0, 2, 100);
        for block in 0..(sr * seconds / 128.0) as usize {
            if block % 20 == 0 {
                inst.midi(0x90, 48 + (block / 20 % 24) as u8, 100);
            }
            inst.render(&mut out);
        }
        let cpu = start.elapsed().as_secs_f32();
        println!("wg:{:<17} {:.0}x real time, {:.2}% of one core", profile.id, seconds / cpu, cpu / seconds * 100.0);
    }
    for profile in DW_HYBRID_PROFILES {
        let mut inst = HybridInstrument::new(sr, profile);
        let start = Instant::now();
        inst.midi(0xb0, 2, 100);
        for block in 0..(sr * seconds / 128.0) as usize {
            if block % 20 == 0 {
                inst.midi(0x90, 48 + (block / 20 % 24) as u8, 100);
            }
            inst.render_stereo(&mut out, &mut out_r);
        }
        let cpu = start.elapsed().as_secs_f32();
        println!("hyb:{:<16} {:.0}x real time, {:.2}% of one core", profile.id, seconds / cpu, cpu / seconds * 100.0);
    }
}
