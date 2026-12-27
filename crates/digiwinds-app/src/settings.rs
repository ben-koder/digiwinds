//! What is remembered between runs: the setup and the device choices, as small JSON files in the
//! user's configuration directory. A damaged file falls back to safe values.

use std::path::{Path, PathBuf};

use digiwinds_core::EngineKind;
use serde_json::{json, Value};

use crate::devices::DeviceSettings;
use crate::presets::Presets;
use crate::routing::Routing;
use crate::session::Setup;
use crate::take::{
    controller_from_value, controller_to_value, fx_from_value, fx_to_value, tuning_from_value, tuning_to_value,
};

const APP: &str = "digiwinds";

fn base(windows: &str, xdg: &str, home: &str) -> Option<PathBuf> {
    if cfg!(windows) {
        return std::env::var_os(windows).map(PathBuf::from);
    }
    std::env::var_os(xdg).map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(home)))
}

/// `$XDG_CONFIG_HOME/digiwinds` or `~/.config/digiwinds`; `%APPDATA%\digiwinds` on Windows.
pub fn config_dir() -> Option<PathBuf> {
    Some(base("APPDATA", "XDG_CONFIG_HOME", ".config")?.join(APP))
}

/// `$XDG_DATA_HOME/digiwinds` or `~/.local/share/digiwinds`; `%LOCALAPPDATA%\digiwinds` on Windows.
pub fn data_dir() -> Option<PathBuf> {
    Some(base("LOCALAPPDATA", "XDG_DATA_HOME", ".local/share")?.join(APP))
}

fn write(path: &Path, value: &Value) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, serde_json::to_vec_pretty(value)?)?;
    std::fs::rename(temp, path)
}

fn read(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

pub fn setup_to_json(s: &Setup) -> Value {
    json!({
        "engine": s.engine.id(),
        "instrument": s.instrument,
        "program": s.program,
        "volume": s.volume,
        "band": s.band,
        "floor": s.floor,
        "controller": controller_to_value(&s.controller),
        "effects": fx_to_value(&s.fx),
        "tuning": tuning_to_value(&s.tuning),
        "autoAudition": s.auto_audition,
        "switchAtRest": s.switch_at_rest,
    })
}

pub fn setup_from_json(v: &Value) -> Setup {
    let d = Setup::default();
    let byte = |key: &str, default: u8| v[key].as_u64().map_or(default, |n| n.min(100) as u8);
    Setup {
        engine: v["engine"].as_str().and_then(EngineKind::from_id).unwrap_or(d.engine),
        instrument: v["instrument"].as_str().filter(|s| !s.is_empty()).map_or(d.instrument, str::to_string),
        program: byte("program", d.program).min(99),
        volume: byte("volume", d.volume),
        band: byte("band", d.band),
        floor: byte("floor", d.floor),
        controller: controller_from_value(v["controller"].clone()).unwrap_or(d.controller),
        fx: fx_from_value(v["effects"].clone()).unwrap_or(d.fx),
        tuning: tuning_from_value(v["tuning"].clone()).unwrap_or(d.tuning),
        auto_audition: v["autoAudition"].as_bool().unwrap_or(d.auto_audition),
        switch_at_rest: v["switchAtRest"].as_bool().unwrap_or(d.switch_at_rest),
        ..Setup::default()
    }
}

pub fn load_setup(path: &Path) -> Option<Setup> {
    read(path).map(|v| setup_from_json(&v))
}

pub fn save_setup(path: &Path, setup: &Setup) -> std::io::Result<()> {
    write(path, &setup_to_json(setup))
}

pub fn devices_to_json(d: &DeviceSettings) -> Value {
    json!({
        "host": d.host,
        "output": d.output,
        "buffer": d.buffer,
        "rate": d.rate,
        "midi": d.midi,
        "midiDelayUs": d.midi_delay_us,
    })
}

pub fn devices_from_json(v: &Value) -> DeviceSettings {
    let d = DeviceSettings::default();
    let text = |key: &str| v[key].as_str().unwrap_or("").to_string();
    DeviceSettings {
        host: text("host"),
        output: text("output"),
        buffer: v["buffer"].as_u64().filter(|b| *b <= 65_536).map_or(d.buffer, |b| b as u32),
        rate: v["rate"].as_u64().map_or(0, |r| r.min(384_000) as u32),
        midi: text("midi"),
        midi_delay_us: v["midiDelayUs"].as_u64().map(|us| us.min(100_000) as u32),
    }
}

pub fn load_devices(path: &Path) -> Option<DeviceSettings> {
    read(path).map(|v| devices_from_json(&v))
}

pub fn save_devices(path: &Path, devices: &DeviceSettings) -> std::io::Result<()> {
    write(path, &devices_to_json(devices))
}

pub fn save_routing(path: &Path, routing: &Routing) -> std::io::Result<()> {
    write(path, &serde_json::to_value(routing)?)
}

/// `None` if there are none yet; an error if the file cannot be used.
pub fn load_presets(path: &Path) -> Option<Result<Presets, String>> {
    let text = std::fs::read(path).ok()?;
    let read = || {
        let mut presets = Presets::default();
        presets.load(&serde_json::from_slice(&text).map_err(|e| e.to_string())?)?;
        presets.to_save();
        Ok(presets)
    };
    Some(read())
}

pub fn save_presets(path: &Path, document: &Value) -> std::io::Result<()> {
    write(path, document)
}

/// `YYYYMMDD-HHMMSS` for Unix seconds (days-to-civil, Howard Hinnant).
pub fn utc_stamp(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}{month:02}{day:02}-{:02}{:02}{:02}", rem / 3600, rem / 60 % 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use digiwinds_core::perform::{Temperament, Tuning};

    use super::*;

    #[test]
    fn device_settings_survive_the_json_file() {
        let d = DeviceSettings {
            host: "ASIO".into(),
            output: "Example USB ASIO".into(),
            buffer: 128,
            rate: 48_000,
            midi: "ble:WIDI".into(),
            midi_delay_us: Some(8_000),
        };
        assert_eq!(devices_from_json(&devices_to_json(&d)), d);
        assert_eq!(devices_from_json(&devices_to_json(&DeviceSettings::default())), DeviceSettings::default());
        // A damaged file falls back to safe values.
        let bad = json!({"buffer": -1, "rate": "fast", "midiDelayUs": -3});
        assert_eq!(devices_from_json(&bad), DeviceSettings::default());
    }

    #[test]
    fn the_setup_survives_the_json_file() {
        let mut s =
            Setup { instrument: "user:mine".into(), volume: 55, band: 30, switch_at_rest: true, ..Setup::default() };
        s.controller.breath_max = 118;
        s.fx.room_mix = 40;
        s.tuning = Tuning { a4: 415, temperament: Temperament::Meantone, root: 2 };
        assert_eq!(setup_from_json(&setup_to_json(&s)), s);
        // Files from before the controller settings were saved.
        assert_eq!(setup_from_json(&json!({ "volume": 55 })).controller, Setup::default().controller);
        assert_eq!(setup_from_json(&json!({ "volume": 55 })).tuning, Tuning::default());
    }

    #[test]
    fn take_names_use_utc_time() {
        assert_eq!(utc_stamp(0), "19700101-000000");
        assert_eq!(utc_stamp(1_791_640_292), "20261010-135132");
        assert_eq!(utc_stamp(951_782_400), "20000229-000000");
    }
}
