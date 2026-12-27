//! Audio outputs by name: one that stays the same from start to start, and which one to take when
//! nobody is there to choose.
//!
//! ALSA gives many devices the same description, and numbers the cards in the order they were
//! found. So its devices are named by description and address, with the card's own short name:
//! `USB Speaker, USB Audio (hw:CARD=Speaker,DEV=0)`.

use cpal::traits::DeviceTrait;

/// The name an output is listed, saved and found under.
pub fn name(device: &cpal::Device) -> Option<String> {
    let description = device.description().ok()?.name().to_string();
    #[cfg(target_os = "linux")]
    if let Some(address) = alsa::address(device) {
        return Some(if description == address { address } else { format!("{description} ({address})") });
    }
    Some(description)
}

/// Where in `names` the wanted output is: by its full name, by its address, else by a part of the
/// name, whatever its case.
pub fn find(wanted: &str, names: &[Option<String>]) -> Option<usize> {
    let lower = wanted.to_lowercase();
    let address = format!("({wanted})");
    let first = |fits: &dyn Fn(&str) -> bool| names.iter().position(|n| n.as_deref().is_some_and(fits));
    first(&|n| n == wanted).or_else(|| first(&|n| n.ends_with(&address))).or_else(|| {
        // Names saved before the address was a part of them, and what a user types.
        first(&|n| n.to_lowercase().contains(&lower))
    })
}

/// The names to choose from: each once, without ALSA's variants for speakers that a wind
/// instrument has no use for. They can still be asked for by name.
pub fn listed(names: impl Iterator<Item = String>) -> Vec<String> {
    let mut listed: Vec<String> = Vec::new();
    for name in names {
        let address = name.rsplit_once('(').map_or(name.as_str(), |(_, address)| address);
        let left_out = ["surround", "front:", "side:", "rear:", "center_lfe:", "null)"];
        if !left_out.iter().any(|kind| address.starts_with(kind)) && !listed.contains(&name) {
            listed.push(name);
        }
    }
    listed
}

#[cfg(target_os = "linux")]
pub use alsa::{cards, computes_here, preferred};

#[cfg(target_os = "linux")]
mod alsa {
    use std::path::Path;

    use cpal::traits::DeviceTrait;

    const PROC: &str = "/proc/asound";

    /// The ALSA address of a device, with the card's name where cpal has only its number.
    pub fn address(device: &cpal::Device) -> Option<String> {
        let id = device.id().ok()?;
        (id.host() == cpal::HostId::Alsa).then(|| lasting(id.id(), Path::new(PROC)))
    }

    /// `hw:CARD=2,DEV=0` as `hw:CARD=Speaker,DEV=0`.
    fn lasting(address: &str, proc: &Path) -> String {
        let named = || {
            let (kind, rest) = address.split_once(":CARD=")?;
            let (card, rest) = rest.split_once(',').unwrap_or((rest, ""));
            card.parse::<u32>().ok()?;
            let name = std::fs::read_to_string(proc.join(format!("card{card}/id"))).ok()?;
            let comma = if rest.is_empty() { "" } else { "," };
            Some(format!("{kind}:CARD={}{comma}{rest}", name.trim()))
        };
        named().unwrap_or_else(|| address.to_string())
    }

    /// What the system says about its sound cards. Differs once one is plugged in or out.
    pub fn cards() -> String {
        std::fs::read_to_string(Path::new(PROC).join("cards")).unwrap_or_default()
    }

    /// Whether the thread that plays on this device feeds the hardware itself. Those that hand the
    /// sound to a server, or never wait (`null`), are not to run at real-time priority.
    pub fn computes_here(device: &cpal::Device) -> bool {
        match address(device) {
            Some(address) if address.contains(":CARD=") => true,
            Some(address) => matches!(address.as_str(), "default" | "sysdefault") && !sound_server(),
            // PipeWire's own callback, which waits for its graph.
            None => true,
        }
    }

    fn sound_server() -> bool {
        let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR") else { return false };
        ["pipewire-0", "pulse/native"].iter().any(|socket| Path::new(&dir).join(socket).exists())
    }

    /// The addresses to try when nobody chose an output, the best first: a USB speaker or headphone
    /// adapter, a USB device that is also a MIDI device (an audio interface, or an instrument with a
    /// sound output of its own), a built-in output, a screen.
    pub fn preferred() -> Vec<String> {
        preferred_in(Path::new(PROC))
    }

    fn preferred_in(proc: &Path) -> Vec<String> {
        let text = std::fs::read_to_string(proc.join("cards")).unwrap_or_default();
        let mut found: Vec<(u32, u32, u32, String)> = text.lines().flat_map(|line| card(line, proc)).collect();
        found.sort();
        let addresses = |(_, _, device, id): (u32, u32, u32, String)| {
            // Directly if the hardware takes a format we have, else with ALSA's conversion. Some
            // screens only play through the setup ALSA has for their card.
            [
                format!("hw:CARD={id},DEV={device}"),
                format!("plughw:CARD={id},DEV={device}"),
                format!("sysdefault:CARD={id}"),
            ]
        };
        found.into_iter().flat_map(addresses).collect()
    }

    /// Rank, number, playback device and name for each output in a line of `/proc/asound/cards`:
    /// ` 1 [Speaker        ]: USB-Audio - USB Speaker`.
    fn card(line: &str, proc: &Path) -> Vec<(u32, u32, u32, String)> {
        let head = || {
            let (number, rest) = line.split_once('[')?;
            let (id, rest) = rest.split_once("]:")?;
            Some((number.trim().parse::<u32>().ok()?, id.trim().to_string(), rest.trim().to_lowercase()))
        };
        let Some((number, id, kind)) = head() else { return Vec::new() };
        let dir = proc.join(format!("card{number}"));
        let entries: Vec<String> = std::fs::read_dir(&dir)
            .map(|all| all.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        let midi = entries.iter().any(|e| e.starts_with("midi"));
        let outputs = entries.iter().filter_map(|e| e.strip_prefix("pcm")?.strip_suffix('p')?.parse::<u32>().ok());
        let rank = |device: u32| {
            let info = std::fs::read_to_string(dir.join(format!("pcm{device}p/info"))).unwrap_or_default();
            if kind.starts_with("loopback") || kind.starts_with("dummy") {
                None
            } else if kind.starts_with("usb-audio") {
                Some(u32::from(midi))
            } else if kind.contains("hdmi") || info.to_lowercase().contains("hdmi") {
                Some(3)
            } else {
                Some(2)
            }
        };
        outputs.filter_map(|device| Some((rank(device)?, number, device, id.clone()))).collect()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// A machine with a screen, a wind controller, an audio interface, a speaker and a
        /// loopback, as the system would describe it.
        fn machine() -> std::path::PathBuf {
            static MADE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("dw-outputs-{}-{n}", std::process::id()));
            let cards = "\
 0 [vc4hdmi0       ]: vc4-hdmi - vc4-hdmi-0
                      vc4-hdmi-0
 1 [Winds          ]: USB-Audio - Wind Controller
                      A wind controller at usb-1, full speed
 2 [Interface      ]: USB-Audio - Interface
                      An interface at usb-2, high speed
 3 [Speaker        ]: USB-Audio - USB Speaker
                      A speaker at usb-3, full speed
 4 [Loopback       ]: Loopback - Loopback
                      Loopback 1
 5 [Board          ]: HDA-Intel - Board
                      Board at 0
";
            for (card, id, entries) in [
                (0, "vc4hdmi0", &["pcm0p"][..]),
                (1, "Winds", &["midi0"]),
                (2, "Interface", &["midi0", "pcm0p", "pcm0c"]),
                (3, "Speaker", &["pcm0p"]),
                (4, "Loopback", &["pcm0p"]),
                (5, "Board", &["pcm3p", "pcm0p"]),
            ] {
                let card = dir.join(format!("card{card}"));
                for entry in entries {
                    std::fs::create_dir_all(card.join(entry)).unwrap();
                    let info = if *entry == "pcm3p" { "id: HDMI 0" } else { "id: Analog" };
                    std::fs::write(card.join(entry).join("info"), info).unwrap();
                }
                std::fs::write(card.join("id"), format!("{id}\n")).unwrap();
            }
            std::fs::write(dir.join("cards"), cards).unwrap();
            dir
        }

        #[test]
        fn a_speaker_goes_before_an_interface_the_board_and_a_screen() {
            let dir = machine();
            let hw: Vec<String> = preferred_in(&dir).into_iter().filter(|a| a.starts_with("hw:")).collect();
            std::fs::remove_dir_all(&dir).unwrap();
            let expected = ["Speaker,DEV=0", "Interface,DEV=0", "Board,DEV=0", "vc4hdmi0,DEV=0", "Board,DEV=3"];
            assert_eq!(hw, expected.map(|e| format!("hw:CARD={e}")));
        }

        #[test]
        fn an_address_keeps_when_the_cards_are_numbered_anew() {
            let dir = machine();
            let named = ["hw:CARD=3,DEV=0", "sysdefault:CARD=3", "hw:CARD=Speaker,DEV=0", "hw:CARD=9,DEV=0", "default"]
                .map(|a| lasting(a, &dir));
            std::fs::remove_dir_all(&dir).unwrap();
            let expected = [
                "hw:CARD=Speaker,DEV=0",
                "sysdefault:CARD=Speaker",
                "hw:CARD=Speaker,DEV=0",
                "hw:CARD=9,DEV=0",
                "default",
            ];
            assert_eq!(named, expected);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_output_is_found_by_name_address_or_part() {
        let names = [
            "Speaker, USB Audio (sysdefault:CARD=Speaker)",
            "Speaker, USB Audio (plughw:CARD=Speaker,DEV=0)",
            "Speaker, USB Audio (hw:CARD=Speaker,DEV=0)",
        ]
        .map(|n| Some(n.to_string()));
        assert_eq!(find("Speaker, USB Audio (hw:CARD=Speaker,DEV=0)", &names), Some(2));
        assert_eq!(find("hw:CARD=Speaker,DEV=0", &names), Some(2));
        assert_eq!(find("plughw:CARD=Speaker,DEV=0", &names), Some(1));
        assert_eq!(find("speaker, usb audio", &names), Some(0));
        assert_eq!(find("Headphones", &names), None);
    }
}
