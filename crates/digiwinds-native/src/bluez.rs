//! What BlueZ can do and btleplug does not offer: pairing, forgetting a pairing the other side no
//! longer has, and why a link ended.
//!
//! The calls block (pairing can take many seconds): make them off the thread that reads MIDI.
//! Devices go by the path btleplug shows as their id, such as `hci0/dev_00_11_22_33_44_55`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, Once, PoisonError};
use std::time::{Duration, Instant};

use dbus::arg::RefArg;
use dbus::blocking::stdintf::org_freedesktop_dbus::Properties;
use dbus::blocking::Connection;
use dbus::message::MatchRule;

const SERVICE: &str = "org.bluez";
const DEVICE: &str = "org.bluez.Device1";
const LE_BEARER: &str = "org.bluez.Bearer.LE1";
const ANSWER: Duration = Duration::from_secs(2);
/// BlueZ itself gives up on a device that does not answer after some 30 s.
const PAIRING: Duration = Duration::from_secs(40);

/// The adapter to use, such as `hci0`; `None` if there is none. BlueZ is not asked, since that would start
/// it again and again on a computer without one, and it names several in any order.
///
/// One that was plugged in goes before a built-in one: it is there for a reason.
pub fn adapter() -> Option<String> {
    let class = Path::new("/sys/class/bluetooth");
    // Links are listed next to the adapters, as `hci0:1`.
    let names = std::fs::read_dir(class).ok()?.filter_map(|e| e.ok()?.file_name().into_string().ok());
    let plugged = |name: &str| {
        let device = class.join(name).join("device").canonicalize().ok()?;
        std::fs::read_to_string(device.parent()?.join("removable")).ok()
    };
    choose(names.map(|name| (plugged(&name).is_some_and(|r| r.trim() == "removable"), name)))
}

fn choose(adapters: impl Iterator<Item = (bool, String)>) -> Option<String> {
    adapters
        .filter_map(|(plugged, name)| Some((!plugged, name.strip_prefix("hci")?.parse::<u32>().ok()?)))
        .min()
        .map(|(_, number)| format!("hci{number}"))
}

/// Why a link ended, as BlueZ tells it since version 5.82.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// Nothing was heard for as long as the link allows.
    Timeout,
    Remote,
    Local,
    /// The device does not have the key any more that it was paired with.
    Authentication,
}

impl Reason {
    fn named(name: &str) -> Option<Self> {
        Some(match name.rsplit('.').next()? {
            "Timeout" => Self::Timeout,
            "Remote" => Self::Remote,
            "Local" => Self::Local,
            "Authentication" => Self::Authentication,
            _ => return None,
        })
    }

    pub fn text(self) -> &'static str {
        match self {
            Self::Timeout => "nothing was heard from it any more: out of reach, disturbed, or without power",
            Self::Remote => "it ended the link itself",
            Self::Local => "this computer ended the link",
            Self::Authentication => "it does not know this computer any more",
        }
    }
}

type Reasons = HashMap<String, (Reason, Instant)>;
static REASONS: Mutex<Option<Reasons>> = Mutex::new(None);

fn reasons() -> MutexGuard<'static, Option<Reasons>> {
    REASONS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts to take note of why links end, once.
pub fn watch() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        std::thread::spawn(|| {
            let listen = || -> Result<(), dbus::Error> {
                let bus = Connection::new_system()?;
                let rule = MatchRule::new_signal(DEVICE, "Disconnected");
                bus.add_match(rule, |(reason, _): (String, String), _, message| {
                    if let (Some(path), Some(reason)) = (message.path(), Reason::named(&reason)) {
                        let path = path.trim_start_matches("/org/bluez/").to_string();
                        reasons().get_or_insert_default().insert(path, (reason, Instant::now()));
                    }
                    true
                })?;
                loop {
                    bus.process(Duration::from_secs(60))?;
                }
            };
            if let Err(e) = listen() {
                crate::say!("ble: the reasons for lost links are not known: {e}");
            }
        });
    });
}

/// Why the device's link ended, if it did after `since`.
pub fn why(device: &str, since: Instant) -> Option<Reason> {
    reasons().as_ref()?.get(device).filter(|(_, at)| *at >= since).map(|(reason, _)| *reason)
}

fn path(device: &str) -> String {
    format!("/org/bluez/{device}")
}

fn short(e: dbus::Error) -> String {
    let name = e.name().unwrap_or_default().rsplit('.').next().unwrap_or_default().to_string();
    e.message().filter(|m| !m.is_empty()).map_or(name, String::from)
}

pub fn paired(device: &str) -> Option<bool> {
    let bus = Connection::new_system().ok()?;
    bus.with_proxy(SERVICE, path(device), ANSWER).get(DEVICE, "Paired").ok()
}

/// Pairs without a code, as instruments do; connects first if need be. No agent is involved: BlueZ
/// takes a program that has none for one that can neither show nor ask anything.
pub fn pair(device: &str) -> Result<(), String> {
    let bus = Connection::new_system().map_err(short)?;
    let proxy = bus.with_proxy(SERVICE, path(device), PAIRING);
    match proxy.method_call::<(), _, _, _>(DEVICE, "Pair", ()) {
        Err(e) if e.name() != Some("org.bluez.Error.AlreadyExists") => Err(short(e)),
        _ => Ok(()),
    }
}

/// Removes the device with its pairing. It is found again by a scan.
pub fn forget(device: &str) -> Result<(), String> {
    let bus = Connection::new_system().map_err(short)?;
    let adapter = device.split_once('/').map_or(device, |(adapter, _)| adapter);
    let object = dbus::Path::new(path(device)).map_err(|_| "not a device")?;
    let proxy = bus.with_proxy(SERVICE, path(adapter), ANSWER);
    proxy.method_call::<(), _, _, _>("org.bluez.Adapter1", "RemoveDevice", (object,)).map_err(short)
}

/// How the link is kept, where BlueZ tells: often the instrument has asked for something else than
/// this computer offered.
pub fn terms(device: &str) -> Option<String> {
    let bus = Connection::new_system().ok()?;
    let all = bus.with_proxy(SERVICE, path(device), ANSWER).get_all(LE_BEARER).ok()?;
    let number = |name: &str| all.get(name).and_then(|v| v.0.as_u64());
    let (interval, timeout) = (number("Interval")?, number("SupervisionTimeout")?);
    // In units of 1.25 ms and of 10 ms.
    Some(format!(
        "a message every {} ms at most, skips {}, given up after {} ms",
        interval as f64 * 1.25,
        number("Latency").unwrap_or(0),
        timeout * 10
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_is_known_by_its_last_word() {
        assert_eq!(Reason::named("org.bluez.Reason.Timeout"), Some(Reason::Timeout));
        assert_eq!(Reason::named("org.bluez.Reason.Unknown"), None);
    }

    #[test]
    fn an_adapter_that_was_plugged_in_goes_first() {
        let choose = |list: &[(bool, &str)]| choose(list.iter().map(|(plugged, name)| (*plugged, name.to_string())));
        assert_eq!(choose(&[]), None);
        assert_eq!(choose(&[(false, "hci1"), (false, "hci0:3"), (false, "hci0")]).as_deref(), Some("hci0"));
        assert_eq!(choose(&[(false, "hci0"), (true, "hci10"), (true, "hci2")]).as_deref(), Some("hci2"));
    }

    #[test]
    fn only_a_reason_given_since_then_counts() {
        let before = Instant::now();
        reasons().get_or_insert_default().insert("hci9/dev_X".into(), (Reason::Remote, Instant::now()));
        assert_eq!(why("hci9/dev_X", before), Some(Reason::Remote));
        assert_eq!(why("hci9/dev_X", Instant::now() + Duration::from_secs(1)), None);
        assert_eq!(why("hci9/dev_Y", before), None);
    }
}
