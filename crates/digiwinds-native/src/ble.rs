//! Direct BLE-MIDI input (btleplug): scan, connect, subscribe, decode, measure.
//!
//! No OS MIDI routing is involved, and the same decoder (`digiwinds_core::ble_midi`)
//! serves any other BLE transport.
//!
//! BlueZ / Bazzite / SteamOS compatibility notes:
//! - Many BLE-MIDI adapters (notably CME WIDI Master / WIDI Jack / WIDI Bud) either put their
//!   128-bit BLE-MIDI service UUID in the scan-response packet or are already cached/bonded in
//!   BlueZ with an empty `UUIDs` property until GATT discovery runs. Passing a UUID `ScanFilter`
//!   to BlueZ (`SetDiscoveryFilter`) causes `bluetoothd` to hide those devices completely!
//! - We therefore scan with `ScanFilter::default()`, inspect already-connected and cached BlueZ
//!   devices as well as live advertisements, match by BLE-MIDI service UUID *or* common BLE-MIDI
//!   adapter names (when no explicit `--ble <name>` filter was given), and verify the BLE-MIDI
//!   characteristic via GATT discovery.
//! - A lost link does not end the stream of notifications: it is only silent from then on. The
//!   adapter's events tell of the loss.
//! - Some instruments (Roland's Aerophones) serve MIDI only to a computer they are paired with. A
//!   device that offers MIDI and does not let us in is therefore paired, without a question.

use std::collections::{HashMap, HashSet};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use btleplug::api::{BDAddr, Central, CentralEvent, Manager as _, Peripheral as _, ScanFilter, ValueNotification};
use btleplug::platform::{Adapter, Manager, Peripheral};
use digiwinds_core::ble_midi::{self, ClockMap, Decoder};
use futures::future::Either;
use futures::{Stream, StreamExt};
use uuid::Uuid;

const RETRY: Duration = Duration::from_secs(2);
/// After a link that worked was lost the device is wanted back at once, and for this long no other
/// is taken in its place.
const RETRY_LOST: Duration = Duration::from_millis(200);
const HOLD: Duration = Duration::from_secs(20);
/// A device that is known but not heard is tried only when a scan this long found no other.
const LISTEN: Duration = Duration::from_secs(3);
/// While another input plays over this adapter, looking for a device takes turns with it: a scan
/// uses the same radio.
const SCAN: Duration = Duration::from_secs(2);
const SCAN_PAUSE: Duration = Duration::from_secs(10);
/// A link is asked whether it is still there after this long without a message.
const QUIET: Duration = Duration::from_secs(1);
/// A paired device that connects and so often does not let us in is paired anew.
#[cfg(target_os = "linux")]
const REFUSALS: u32 = 3;
const MIN_EVENT_GAP_MS: f32 = 2.0;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// The initial read is optional (see `open_midi`), so do not let BlueZ's 30 s D-Bus timeout stall setup.
const READ_TIMEOUT: Duration = Duration::from_secs(2);
const REPORT_EVERY: Duration = Duration::from_secs(2);
/// "Best case" is the minimum over the last one to two of these windows, so clock drift
/// between the device and this host (tens of ppm) stays below a millisecond.
const BEST_WINDOW: Duration = Duration::from_secs(5);

/// Heuristic substrings for BLE-MIDI adapters whose BlueZ cache entry omits the 128-bit MIDI UUID
/// prior to GATT service resolution (e.g. CME WIDI Master / Jack / Uhost, Yamaha MD-BT01, Roland WM-1).
const KNOWN_BLE_MIDI_NAMES: &[&str] = &[
    "widi",
    "midi",
    "ewi",
    "cme",
    "md-bt",
    "ud-bt",
    "wu-bt",
    "wm-1",
    "mi.1",
    "puc+",
    "aerophone",
    "ae-01",
    "ae-05",
    "ae-10",
    "ae-20",
    "ae-30",
    "nuvi",
    "sylphyo",
];

pub struct BleOptions {
    /// Case-insensitive device-name substring; `None` accepts any BLE-MIDI device.
    pub name: Option<String>,
    /// Print each decoded message with its timestamp.
    pub verbose: bool,
}

/// Runs the BLE-MIDI input on its own thread. `on_message(at_us, message)` receives each decoded
/// MIDI message with the time it was played, on the [`crate::timing::now_us`] clock: the
/// sender's timestamps placed on the host clock, so link jitter does not show in the spacing.
///
/// `on_packet(arrival_us, payload)` sees every notification as it arrived, before decoding (for
/// recording the link's raw timing).
///
/// `on_link` hears the device's name when it is connected, and why it is not when it is lost or
/// cannot be used.
///
/// The input runs until the returned handle is dropped or stopped.
pub fn spawn(
    options: BleOptions,
    on_message: impl FnMut(u64, &[u8]) + Send + 'static,
    on_packet: impl FnMut(u64, &[u8]) + Send + 'static,
    on_link: impl FnMut(Result<&str, &str>) + Send + 'static,
) -> BleHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    std::thread::Builder::new()
        .name("ble-midi".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
            runtime.block_on(run(options, on_message, on_packet, on_link, flag));
        })
        .expect("spawn ble thread");
    BleHandle { stop }
}

/// Stops the BLE input (and disconnects the device) when dropped.
pub struct BleHandle {
    stop: Arc<AtomicBool>,
}

impl Drop for BleHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// A device an input of this program is on, so that no other input takes it.
struct Ours(BDAddr);

static TAKEN: Mutex<Vec<BDAddr>> = Mutex::new(Vec::new());

impl Ours {
    fn taken() -> MutexGuard<'static, Vec<BDAddr>> {
        TAKEN.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn take(address: BDAddr) -> Option<Self> {
        let mut taken = Self::taken();
        if taken.contains(&address) {
            return None;
        }
        taken.push(address);
        Some(Self(address))
    }
}

impl Drop for Ours {
    fn drop(&mut self) {
        Self::taken().retain(|a| *a != self.0);
    }
}

/// What earlier attempts of an input have taught.
#[derive(Default)]
struct Known {
    /// Taken for MIDI devices by their name, and are not.
    not_midi: HashSet<BDAddr>,
    /// How often in a row a device connected and did not let us in.
    refused: HashMap<BDAddr, u32>,
    /// The device that played last, and when its link was lost.
    last: Option<(BDAddr, Instant)>,
}

/// Why a session ended.
enum End {
    Stopped,
    /// The device played, and is gone.
    Lost(String),
    /// There is no device, or it cannot be used.
    Failed(String),
}

impl From<String> for End {
    fn from(why: String) -> Self {
        Self::Failed(why)
    }
}

async fn run(
    options: BleOptions,
    mut on_message: impl FnMut(u64, &[u8]),
    mut on_packet: impl FnMut(u64, &[u8]),
    mut on_link: impl FnMut(Result<&str, &str>),
    stop: Arc<AtomicBool>,
) {
    #[cfg(target_os = "linux")]
    crate::bluez::watch();
    let mut last_error = String::new();
    let mut known = Known::default();
    while !stop.load(Ordering::Relaxed) {
        let end = session(&options, &mut on_message, &mut on_packet, &mut on_link, &mut known, &stop).await;
        if stop.load(Ordering::Relaxed) {
            break;
        }
        match end {
            End::Stopped => break,
            End::Lost(why) => {
                on_link(Err(&why));
                crate::say!("ble: {why}");
                last_error.clear();
                tokio::time::sleep(RETRY_LOST).await;
            }
            End::Failed(why) => {
                on_link(Err(&why));
                // Print a persistent failure once, not every retry.
                if why != last_error {
                    crate::say!("ble: {why}");
                    last_error = why;
                }
                tokio::time::sleep(RETRY).await;
            }
        }
    }
}

const NO_ADAPTER: &str = "no Bluetooth adapter";

#[cfg(target_os = "linux")]
async fn adapter() -> Result<Adapter, String> {
    let name = crate::bluez::adapter().ok_or(NO_ADAPTER)?;
    for adapter in Manager::new().await.map_err(err)?.adapters().await.map_err(err)? {
        // Such as `hci0 (usb:v1D6Bp0246d0558)`.
        if adapter.adapter_info().await.map_err(err)?.split(' ').next() == Some(&name) {
            return Ok(adapter);
        }
    }
    Err(NO_ADAPTER.into())
}

#[cfg(not(target_os = "linux"))]
async fn adapter() -> Result<Adapter, String> {
    Manager::new().await.map_err(err)?.adapters().await.map_err(err)?.into_iter().next().ok_or(NO_ADAPTER.into())
}

/// What is heard while a link is up.
enum Heard {
    Packet(ValueNotification),
    Gone,
}

async fn session(
    options: &BleOptions,
    on_message: &mut impl FnMut(u64, &[u8]),
    on_packet: &mut impl FnMut(u64, &[u8]),
    on_link: &mut impl FnMut(Result<&str, &str>),
    known: &mut Known,
    stop: &AtomicBool,
) -> End {
    match connected(options, on_message, on_packet, on_link, known, stop).await {
        Ok(end) | Err(end) => end,
    }
}

async fn connected(
    options: &BleOptions,
    on_message: &mut impl FnMut(u64, &[u8]),
    on_packet: &mut impl FnMut(u64, &[u8]),
    on_link: &mut impl FnMut(Result<&str, &str>),
    known: &mut Known,
    stop: &AtomicBool,
) -> Result<End, End> {
    let adapter = adapter().await?;
    let found = find_device(&adapter, options.name.as_deref(), known, stop).await;
    let _ = adapter.stop_scan().await;
    let Some((peripheral, name)) = found? else { return Ok(End::Stopped) };
    let address = peripheral.address();
    let _ours = Ours::take(address).ok_or_else(|| format!("{name} is in use by another input"))?;

    // A link left over from an earlier attempt (or from an OS daemon) can report connected while
    // BlueZ has not resolved its GATT services or holds a stale CCCD state, so always start from a
    // fresh connection.
    if peripheral.is_connected().await.map_err(err)? {
        let _ = peripheral.disconnect().await;
        // Its end is not to be taken for that of the new link.
        for _ in 0..10 {
            tokio::time::sleep(Duration::from_millis(200)).await;
            if !peripheral.is_connected().await.unwrap_or(false) {
                break;
            }
        }
    }
    // From before there is a link, so that no loss of it is missed.
    let events = adapter.events().await.map_err(err)?;
    if known.last.is_none_or(|(last, _)| last != address) {
        crate::say!("ble: connecting to {name}");
    }
    let started = Instant::now();
    if let Err(e) = connect_with_timeout(&peripheral, &name, started).await {
        forgotten(&peripheral, &name, started).await;
        let _ = peripheral.disconnect().await;
        return Err(End::Failed(e));
    }
    let notifications = match let_in(&peripheral, &name, options.verbose).await {
        Ok(notifications) => notifications,
        Err(e) => {
            if e == NO_CHARACTERISTIC && !offers_midi(&peripheral).await {
                known.not_midi.insert(address);
            }
            refused(&peripheral, &name, known, started).await;
            // Drop the link so the next attempt starts from a clean connection.
            let _ = peripheral.disconnect().await;
            return Err(End::Failed(format!("{name}: {e}")));
        }
    };
    known.refused.remove(&address);
    crate::say!("ble: {name} is connected{}", terms(&peripheral).await);
    on_link(Ok(&name));

    let id = peripheral.id();
    let gone = events
        .filter(move |e| futures::future::ready(matches!(e, CentralEvent::DeviceDisconnected(which) if *which == id)));
    let mut heard = futures::stream::select(notifications.map(Heard::Packet), gone.map(|_| Heard::Gone));
    let mut decoder = Decoder::new();
    let mut clock = ClockMap::new();
    let mut meter = Meter::new();
    let mut report_at = Instant::now() + REPORT_EVERY;
    let mut asked = Instant::now();
    loop {
        if stop.load(Ordering::Relaxed) {
            silence(on_message);
            let _ = peripheral.disconnect().await;
            return Ok(End::Stopped);
        }
        let timeout = report_at.saturating_duration_since(Instant::now()).min(Duration::from_millis(100));
        let gone = match tokio::time::timeout(timeout, heard.next()).await {
            Ok(Some(Heard::Packet(notification))) => {
                let arrival = Instant::now();
                let arrival_us = crate::timing::instant_us(arrival);
                let arrival_ms = arrival_us as f64 / 1000.0;
                on_packet(arrival_us, &notification.value);
                if options.verbose {
                    crate::say!("ble: raw {:02x?}", notification.value);
                }
                meter.packet(arrival);
                decoder.decode(&notification.value, |timestamp, message| {
                    meter.message(arrival, timestamp);
                    if options.verbose {
                        crate::say!("ble: t={timestamp:4} {message:02x?}");
                    }
                    let played_ms = clock.map(arrival_ms, timestamp);
                    on_message((played_ms * 1000.0) as u64, message);
                });
                asked = arrival;
                false
            }
            Ok(Some(Heard::Gone) | None) => true,
            // No event comes if the Bluetooth service itself went away.
            Err(_) if asked.elapsed() >= QUIET => {
                asked = Instant::now();
                !peripheral.is_connected().await.unwrap_or(false)
            }
            Err(_) => false,
        };
        if gone {
            // First of all: a lost link must not leave a note droning.
            silence(on_message);
            known.last = Some((address, Instant::now()));
            return Err(End::Lost(format!(
                "{name} was lost after {}{}",
                lasted(started),
                why(&peripheral, started).await
            )));
        }
        if Instant::now() >= report_at {
            if let Some(line) = meter.report(clock.fallbacks()) {
                crate::say!("ble: {line}");
            }
            report_at = Instant::now() + REPORT_EVERY;
        }
    }
}

fn lasted(since: Instant) -> String {
    let seconds = since.elapsed().as_secs();
    if seconds < 120 {
        format!("{seconds} s")
    } else {
        format!("{} min", seconds / 60)
    }
}

/// `open_midi`; a device that offers MIDI and does not let us in is paired, then asked again.
async fn let_in(peripheral: &Peripheral, name: &str, verbose: bool) -> Result<Notifications, String> {
    let e = match open_midi(peripheral, verbose).await {
        Ok(notifications) => return Ok(notifications),
        Err(e) => e,
    };
    #[cfg(target_os = "linux")]
    if offers_midi(peripheral).await && paired(peripheral).await == Some(false) {
        crate::say!("ble: {name} does not let us in unpaired ({e}); pairing");
        let device = peripheral.id().to_string();
        blocking(move || crate::bluez::pair(&device)).await.unwrap_or_else(|| Err("stopped".into())).map_err(|e| {
            format!("could not be paired ({e}); switch its Bluetooth off and on, and disconnect it from other devices")
        })?;
        crate::say!("ble: {name} is paired");
        if !peripheral.is_connected().await.unwrap_or(false) {
            connect_with_timeout(peripheral, name, Instant::now()).await?;
        }
        return open_midi(peripheral, verbose).await;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = name;
    Err(e)
}

#[cfg(target_os = "linux")]
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(work).await.ok()
}

#[cfg(target_os = "linux")]
async fn paired(peripheral: &Peripheral) -> Option<bool> {
    let device = peripheral.id().to_string();
    blocking(move || crate::bluez::paired(&device)).await?
}

async fn offers_midi(peripheral: &Peripheral) -> bool {
    let service = Uuid::from_u128(ble_midi::SERVICE_UUID);
    let told = peripheral.properties().await.ok().flatten().is_some_and(|p| p.services.contains(&service));
    told || peripheral.services().iter().any(|s| s.uuid == service)
}

/// Counts that a device connected and did not let us in. One that is paired and refuses time and again
/// has forgotten the pairing, even if it does not say so.
async fn refused(peripheral: &Peripheral, name: &str, known: &mut Known, since: Instant) {
    let count = known.refused.entry(peripheral.address()).or_default();
    *count += 1;
    #[cfg(target_os = "linux")]
    if *count >= REFUSALS {
        *count = 0;
        unpair(peripheral, name).await;
        return;
    }
    forgotten(peripheral, name, since).await;
}

/// A device that has forgotten its pairing (its own reset, or a pairing with another computer) refuses
/// for ever, and says so: our side of the pairing goes too.
#[cfg(target_os = "linux")]
async fn forgotten(peripheral: &Peripheral, name: &str, since: Instant) {
    let device = peripheral.id().to_string();
    if crate::bluez::why(&device, since) == Some(crate::bluez::Reason::Authentication) {
        unpair(peripheral, name).await;
    }
}

#[cfg(not(target_os = "linux"))]
async fn forgotten(_: &Peripheral, _: &str, _: Instant) {}

#[cfg(target_os = "linux")]
async fn unpair(peripheral: &Peripheral, name: &str) {
    if paired(peripheral).await != Some(true) {
        return;
    }
    crate::say!("ble: {name} seems to have forgotten this computer; it will be paired anew");
    let device = peripheral.id().to_string();
    if let Some(Err(e)) = blocking(move || crate::bluez::forget(&device)).await {
        crate::say!("ble: {name}: {e}");
    }
}

#[cfg(target_os = "linux")]
async fn terms(peripheral: &Peripheral) -> String {
    let device = peripheral.id().to_string();
    let terms = blocking(move || crate::bluez::terms(&device)).await.flatten();
    terms.map(|t| format!(" ({t})")).unwrap_or_default()
}

#[cfg(not(target_os = "linux"))]
async fn terms(_: &Peripheral) -> String {
    String::new()
}

#[cfg(target_os = "linux")]
async fn why(peripheral: &Peripheral, since: Instant) -> String {
    let device = peripheral.id().to_string();
    // The reason is told apart from the loss, about now.
    for _ in 0..5 {
        if let Some(reason) = crate::bluez::why(&device, since) {
            return format!(": {}", reason.text());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    String::new()
}

#[cfg(not(target_os = "linux"))]
async fn why(_: &Peripheral, _: Instant) -> String {
    String::new()
}

/// Lets go of all that a player holds: breath, notes, and the bend.
fn silence(on_message: &mut impl FnMut(u64, &[u8])) {
    let now = crate::timing::now_us();
    on_message(now, &[0xb0, 2, 0]);
    on_message(now, &[0xb0, 123, 0]);
    on_message(now, &[0xb0, 120, 0]);
    on_message(now, &[0xe0, 0, 64]);
}

/// Resolves when the link ended after `since`: no use then to wait for what it was to bring.
#[cfg(target_os = "linux")]
async fn ended(peripheral: &Peripheral, since: Instant) -> &'static str {
    let device = peripheral.id().to_string();
    loop {
        if let Some(reason) = crate::bluez::why(&device, since) {
            return reason.text();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[cfg(not(target_os = "linux"))]
async fn ended(_: &Peripheral, _: Instant) -> &'static str {
    std::future::pending().await
}

async fn connect_with_timeout(peripheral: &Peripheral, name: &str, since: Instant) -> Result<(), String> {
    let connect = std::pin::pin!(tokio::time::timeout(CONNECT_TIMEOUT, peripheral.connect()));
    let ended = std::pin::pin!(ended(peripheral, since));
    match futures::future::select(connect, ended).await {
        Either::Left((Ok(result), _)) => result.map_err(err),
        Either::Left((Err(_), _)) => {
            // Cancel the pending connect, or BlueZ answers the next attempt with "In Progress".
            let _ = peripheral.disconnect().await;
            Err(format!("connecting to {name} timed out; is it on, in range and not held by another host?"))
        }
        Either::Right((why, _)) => Err(format!("{name} went away while connecting: {why}")),
    }
}

type Notifications = Pin<Box<dyn Stream<Item = ValueNotification> + Send>>;

const NO_CHARACTERISTIC: &str = "no MIDI over Bluetooth in it";

/// Discovers the BLE-MIDI characteristic and subscribes to it. Errors here leave the link
/// up; the caller disconnects so the next attempt starts clean.
async fn open_midi(peripheral: &Peripheral, verbose: bool) -> Result<Notifications, String> {
    let characteristic = Uuid::from_u128(ble_midi::CHARACTERISTIC_UUID);
    peripheral.discover_services().await.map_err(err)?;
    let characteristics = peripheral.characteristics();
    // The Roland Aerophone AE-30 reports the I/O characteristic as the 16-bit UUID formed from
    // the last two bytes of the real one (0x6bf3), so accept that form within the MIDI service.
    let truncated = Uuid::from_u128(((characteristic.as_u128() & 0xffff) << 96) | 0x0000_1000_8000_0080_5f9b_34fb);
    let target = characteristics
        .iter()
        .find(|c| c.uuid == characteristic)
        .or_else(|| {
            characteristics
                .iter()
                .find(|c| c.uuid == truncated && c.service_uuid == Uuid::from_u128(ble_midi::SERVICE_UUID))
        })
        .ok_or(NO_CHARACTERISTIC)?;
    // The BLE-MIDI 1.0 spec (§4) has the central issue one GATT Read right after connecting,
    // before enabling notifications.
    let read = tokio::time::timeout(READ_TIMEOUT, peripheral.read(target)).await;
    if verbose {
        crate::say!("ble: initial read: {read:?}");
    }
    // btleplug delivers value changes of every characteristic on the device, and BlueZ reads the
    // Device Information characteristics on connect, so keep only the MIDI one.
    let midi_uuid = target.uuid;
    let notifications =
        peripheral.notifications().await.map_err(err)?.filter(move |n| futures::future::ready(n.uuid == midi_uuid));
    peripheral.subscribe(target).await.map_err(err)?;
    Ok(Box::pin(notifications))
}

pub fn looks_like_ble_midi_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    KNOWN_BLE_MIDI_NAMES.iter().any(|pat| lower.contains(pat))
}

/// What speaks for a device, the most important first. The greatest is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Rank {
    /// It played until just now.
    last: bool,
    /// It is heard, or connected. BlueZ also lists devices it once met.
    here: bool,
    /// It has not refused us.
    willing: bool,
    /// It says that it offers MIDI, or is the one asked for; else only its name suggests it.
    sure: bool,
}

/// The device to connect to, or `None` once stopped.
async fn find_device(
    adapter: &Adapter,
    name: Option<&str>,
    known: &Known,
    stop: &AtomicBool,
) -> Result<Option<(Peripheral, String)>, String> {
    let service = Uuid::from_u128(ble_midi::SERVICE_UUID);
    let wanted = name.map(str::to_lowercase);
    let held = known.last.filter(|(_, lost)| lost.elapsed() < HOLD);
    let started = Instant::now();
    let mut scanning: Option<Instant> = None;
    let mut announced = false;
    while !stop.load(Ordering::Relaxed) {
        if scanning.is_none() {
            // Scan without a BlueZ UUID filter: `SetDiscoveryFilter(UUIDs)` hides bonded/cached WIDI
            // peripherals and adapters whose 128-bit MIDI UUID lives in the scan-response packet.
            // Ignore "AlreadyExists" / "InProgress" if desktop Bluetooth settings is already scanning.
            let _ = adapter.start_scan(ScanFilter::default()).await;
            scanning = Some(Instant::now());
        }
        let mut best: Option<(Rank, Peripheral, String)> = None;
        for peripheral in adapter.peripherals().await.map_err(err)? {
            let address = peripheral.address();
            if known.not_midi.contains(&address) || Ours::taken().contains(&address) {
                continue;
            }
            // One that went away since it was listed.
            let Ok(Some(props)) = peripheral.properties().await else { continue };
            let names = [props.local_name.as_deref(), props.advertisement_name.as_deref()];
            let named = |fits: &dyn Fn(&str) -> bool| names.iter().flatten().any(|n| fits(&n.to_lowercase()));
            let sure = match &wanted {
                Some(w) if named(&|n| n.contains(w)) => true,
                Some(_) => continue,
                None if props.services.contains(&service) || props.service_data.contains_key(&service) => true,
                None if named(&looks_like_ble_midi_name) => false,
                None => continue,
            };
            let rank = Rank {
                last: held.is_some_and(|(last, _)| last == address),
                here: props.rssi.is_some() || peripheral.is_connected().await.unwrap_or(false),
                willing: !known.refused.contains_key(&address),
                sure,
            };
            if best.as_ref().is_none_or(|(before, ..)| rank > *before) {
                let display = names.into_iter().flatten().next().map_or_else(|| address.to_string(), String::from);
                best = Some((rank, peripheral, display));
            }
        }
        // The lost device is connected to without waiting until it is heard: that is quickest.
        let settled = |rank: &Rank| {
            rank.last
                || match held {
                    Some((_, lost)) => lost.elapsed() >= HOLD && rank.here,
                    None => rank.here || started.elapsed() >= LISTEN,
                }
        };
        if let Some((_, peripheral, display)) = best.filter(|(rank, ..)| settled(rank)) {
            return Ok(Some((peripheral, display)));
        }
        if !announced {
            match held {
                Some(_) => crate::say!("ble: waiting for it to come back"),
                None => crate::say!("ble: scanning for {}", name.unwrap_or("a BLE-MIDI / WIDI device")),
            }
            announced = true;
        }
        let mut pause = Duration::from_millis(if held.is_some() { 100 } else { 400 });
        if scanning.is_some_and(|since| since.elapsed() >= SCAN) && !Ours::taken().is_empty() {
            let _ = adapter.stop_scan().await;
            scanning = None;
            pause = SCAN_PAUSE;
        }
        let until = Instant::now() + pause;
        while Instant::now() < until && !stop.load(Ordering::Relaxed) {
            tokio::time::sleep((until - Instant::now()).min(Duration::from_millis(100))).await;
        }
    }
    Ok(None)
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Delivery timing, relative to the best case seen: the sender's and our clocks are
/// unrelated, so only variation (not absolute latency) is observable from the link alone.
struct Meter {
    epoch: Instant,
    last_packet: Option<Instant>,
    gaps_ms: Vec<f32>,
    delays_ms: Vec<f32>,
    packets: u32,
    messages: u32,
    /// `arrival - timestamp` of the first message (ms), the reference for all offsets.
    baseline: Option<f64>,
    /// Offsets since the last report, relative to the baseline.
    offsets: Vec<f32>,
    window_start: Instant,
    window_min: f32,
    previous_min: f32,
}

impl Meter {
    fn new() -> Self {
        Self {
            epoch: Instant::now(),
            last_packet: None,
            gaps_ms: Vec::new(),
            delays_ms: Vec::new(),
            packets: 0,
            messages: 0,
            baseline: None,
            offsets: Vec::new(),
            window_start: Instant::now(),
            window_min: f32::MAX,
            previous_min: f32::MAX,
        }
    }

    fn packet(&mut self, arrival: Instant) {
        self.packets += 1;
        if let Some(last) = self.last_packet {
            let gap = arrival.duration_since(last).as_secs_f32() * 1000.0;
            // Several notifications can arrive within one connection event; ignore those.
            if gap >= MIN_EVENT_GAP_MS {
                self.gaps_ms.push(gap);
            }
        }
        self.last_packet = Some(arrival);
    }

    fn message(&mut self, arrival: Instant, timestamp: u16) {
        self.messages += 1;
        let arrival_ms = arrival.duration_since(self.epoch).as_secs_f64() * 1000.0;
        let raw = arrival_ms - f64::from(timestamp);
        let base = *self.baseline.get_or_insert(raw);
        let period = f64::from(ble_midi::TIMESTAMP_MODULUS);
        let delta = (raw - base).rem_euclid(period);
        let offset = if delta >= period / 2.0 { delta - period } else { delta } as f32;
        if arrival.duration_since(self.window_start) > BEST_WINDOW {
            self.previous_min = self.window_min;
            self.window_min = f32::MAX;
            self.window_start = arrival;
        }
        self.window_min = self.window_min.min(offset);
        self.offsets.push(offset);
    }

    /// Summary since the last report, or `None` if nothing arrived. `fallbacks` is the total of
    /// messages timed by arrival because their timestamp was too old.
    fn report(&mut self, fallbacks: u64) -> Option<String> {
        if self.packets == 0 {
            return None;
        }
        let best = self.window_min.min(self.previous_min);
        self.delays_ms.extend(self.offsets.drain(..).map(|o| o - best));
        let line = format!(
"{} pkts, {} msgs | event gap p10 {:.1} / p50 {:.1} ms | delay above best p50 {:.1} / p95 {:.1} / max {:.1} ms | untimed {}",
            self.packets,
            self.messages,
            percentile(&mut self.gaps_ms, 0.1),
            percentile(&mut self.gaps_ms, 0.5),
            percentile(&mut self.delays_ms, 0.5),
            percentile(&mut self.delays_ms, 0.95),
            percentile(&mut self.delays_ms, 1.0),
            fallbacks,
        );
        self.packets = 0;
        self.messages = 0;
        self.gaps_ms.clear();
        self.delays_ms.clear();
        Some(line)
    }
}

/// `q` in 0..=1; sorts in place. Empty input gives 0.
fn percentile(values: &mut [f32], q: f32) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f32::total_cmp);
    values[((values.len() - 1) as f32 * q).round() as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_belongs_to_one_input() {
        let address = BDAddr::from([1, 2, 3, 4, 5, 6]);
        let ours = Ours::take(address).unwrap();
        assert!(Ours::take(address).is_none());
        drop(ours);
        assert!(Ours::take(address).is_some());
    }

    #[test]
    fn a_device_that_is_heard_goes_before_one_that_was_once_paired() {
        let rank = |last, here, willing, sure| Rank { last, here, willing, sure };
        // An instrument that is switched off, and an adapter known by its name only.
        assert!(rank(false, true, true, false) > rank(false, false, true, true));
        // One that just refused does not keep the other waiting.
        assert!(rank(false, true, true, false) > rank(false, true, false, true));
        assert!(rank(false, true, true, true) > rank(false, true, true, false));
        // The player's own instrument comes back before all others.
        assert!(rank(true, false, true, false) > rank(false, true, true, true));
    }

    #[test]
    fn recognizes_common_ble_midi_adapter_names() {
        assert!(looks_like_ble_midi_name("WIDI Master"));
        assert!(looks_like_ble_midi_name("CME WIDI Jack"));
        assert!(looks_like_ble_midi_name("MD-BT01"));
        assert!(looks_like_ble_midi_name("USB-MIDI BLE"));
        assert!(looks_like_ble_midi_name("AE-30"));
        assert!(!looks_like_ble_midi_name("Xbox Wireless Controller"));
        assert!(!looks_like_ble_midi_name("Sony WH-1000XM5"));
    }
}
