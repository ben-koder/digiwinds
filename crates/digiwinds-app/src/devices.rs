//! Audio and MIDI device choices, as the console edits them. Plain data: the host enumerates
//! what exists ([`DeviceCatalog`]) and applies a choice ([`DeviceSettings`]).

/// The buffer size that leaves it to the program: small, and larger by steps where the output
/// cannot do with it.
pub const AUTO_BUFFER: u32 = 0;
/// Output buffer sizes (frames) to choose from. One that is chosen is kept, even if it stutters.
pub const BUFFERS: [u32; 12] = [16, 32, 48, 64, 96, 128, 192, 256, 384, 512, 768, 1024];
/// Sample rates the device screen offers; 0 lets the host choose (48 kHz when the device can).
pub const RATES: [u32; 5] = [0, 44_100, 48_000, 88_200, 96_000];
/// Extra delay (µs) given to MIDI events on top of one audio period; `None` lets the program find
/// the smallest delay that places every event.
pub const MIDI_DELAYS_US: [Option<u32>; 13] = [
    None,
    Some(0),
    Some(500),
    Some(1_000),
    Some(2_000),
    Some(3_000),
    Some(5_000),
    Some(8_000),
    Some(10_000),
    Some(12_000),
    Some(15_000),
    Some(20_000),
    Some(30_000),
];

/// Prefix of a BLE-MIDI choice in [`DeviceSettings::midi`]: `ble` alone is any device, `ble:<name>` one by name.
pub const BLE: &str = "ble";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceSettings {
    /// Audio API (`WASAPI`, `ASIO`, `ALSA`, …); empty is the system default.
    pub host: String,
    /// Output device name; empty is the host's default device (ASIO has none).
    pub output: String,
    /// Frames, or [`AUTO_BUFFER`].
    pub buffer: u32,
    pub rate: u32,
    /// Empty: automatic (an ALSA/WinMM hardware port, else BLE-MIDI). `ble` / `ble:<name>`, or a port name.
    pub midi: String,
    pub midi_delay_us: Option<u32>,
}

impl Default for DeviceSettings {
    fn default() -> Self {
        Self {
            host: String::new(),
            output: String::new(),
            buffer: AUTO_BUFFER,
            rate: 0,
            midi: String::new(),
            midi_delay_us: None,
        }
    }
}

impl DeviceSettings {
    /// True when applying `other` needs the audio stream rebuilt.
    pub fn audio_differs(&self, other: &Self) -> bool {
        (&self.host, &self.output, self.buffer, self.rate) != (&other.host, &other.output, other.buffer, other.rate)
    }

    /// True when applying `other` needs the MIDI input reopened.
    pub fn midi_differs(&self, other: &Self) -> bool {
        self.midi != other.midi
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostEntry {
    pub name: String,
    pub outputs: Vec<String>,
}

/// What the machine offers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceCatalog {
    pub hosts: Vec<HostEntry>,
    /// Name of the host used when the setting is empty.
    pub default_host: String,
    pub midi_inputs: Vec<String>,
    /// BLE-MIDI is built in.
    pub ble: bool,
}

impl DeviceCatalog {
    /// The host entry for a setting (empty is the default host).
    pub fn host(&self, name: &str) -> Option<&HostEntry> {
        let wanted = if name.is_empty() { self.default_host.as_str() } else { name };
        self.hosts.iter().find(|h| h.name.eq_ignore_ascii_case(wanted))
    }

    /// MIDI choices in list order: automatic, BLE (if built in), then the ports.
    pub fn midi_choices(&self) -> Vec<(String, String)> {
        let mut out = vec![(String::new(), "Automatic".to_string())];
        if self.ble {
            out.push((BLE.to_string(), "BLE-MIDI (any device)".to_string()));
        }
        out.extend(self.midi_inputs.iter().map(|p| (p.clone(), p.clone())));
        out
    }
}
