//! The MIDI inputs of a routing: one connection per source, opened when its port appears and
//! withdrawn from the parts when it goes. Routing happens here, on the backend's input threads.
//! Another routing takes over while playing; inputs both use stay open.
//!
//! `ble` or `ble:<name>` as a port is a Bluetooth device, found and followed by [`crate::ble`].

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use digiwinds_app::devices::BLE;
use digiwinds_app::routing::{lasting_name, Port, Routed, Router, Routing};
use midir::{Ignore, MidiInput, MidiInputConnection};
use rtrb::Producer;
use serde_json::{json, Value};

use crate::engine::Stats;
use crate::say;
use crate::timing::{self, TimedMidi};

const RECHECK: Duration = Duration::from_millis(500);
/// Without a routing, only the list of ports is kept.
const RECHECK_IDLE: Duration = Duration::from_secs(2);

/// Where one part's messages go.
pub struct PartInput {
    pub queue: Producer<TimedMidi>,
    pub panic: Arc<AtomicU64>,
}

/// One source of the routing in use.
struct Heard {
    id: String,
    port: Port,
    /// The last control change, and how many there were: for finding a pedal's number.
    control: Option<(u8, u8)>,
    controls: u64,
}

/// A foot or a finger asked for something that is not music.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pressed {
    /// The next sound of the part's list.
    NextSound(usize),
    /// A control that no part plays: it may be a preset's button.
    Unused(u32),
}

struct Desk {
    router: Router,
    heard: Vec<Heard>,
    parts: Vec<PartInput>,
    pressed: Sender<Pressed>,
    stats: Arc<Stats>,
}

impl Desk {
    fn deliver(parts: &mut [PartInput], pressed: &Sender<Pressed>, at_us: u64, routed: Routed) {
        match routed {
            Routed::Midi { part, msg } => {
                let Some(input) = parts.get_mut(part) else { return };
                // A lost key-up would leave a note hanging: silence that part instead.
                if input.queue.push(TimedMidi { at_us, msg }).is_err() {
                    input.panic.fetch_add(1, Ordering::Release);
                }
            }
            Routed::Silence { part } => {
                if let Some(input) = parts.get(part) {
                    input.panic.fetch_add(1, Ordering::Release);
                }
            }
            Routed::NextSound { part } => drop(pressed.send(Pressed::NextSound(part))),
        }
    }

    fn message(&mut self, port: &Port, at_us: u64, msg: u32) {
        let Desk { router, heard, parts, pressed, stats } = self;
        // A message may still come from an input the routing no longer has.
        let Some(source) = heard.iter().position(|h| h.port == *port) else { return };
        stats.midi_events.fetch_add(1, Ordering::Relaxed);
        if msg & 0xf0 == 0xb0 {
            heard[source].control = Some(((msg >> 8) as u8 & 0x7f, (msg >> 16) as u8 & 0x7f));
            heard[source].controls += 1;
        }
        let mut unused = matches!(msg & 0xf0, 0xb0 | 0xc0);
        router.route(source, msg, |routed| {
            unused = false;
            Self::deliver(parts, pressed, at_us, routed);
        });
        if unused {
            pressed.send(Pressed::Unused(msg)).ok();
        }
    }

    fn lost(&mut self, port: &Port) {
        let Desk { router, heard, parts, pressed, .. } = self;
        let Some(source) = heard.iter().position(|h| h.port == *port) else { return };
        router.disconnect(source, |routed| Self::deliver(parts, pressed, timing::now_us(), routed));
    }

    fn replace(&mut self, routing: Routing) {
        let Desk { router, heard, parts, pressed, .. } = self;
        let mut before = std::mem::take(heard);
        *heard = (0..routing.sources.len())
            .map(|i| {
                let (id, port) = (routing.sources[i].id.clone(), routing.port(i));
                match before.iter().position(|h| h.port == port) {
                    Some(at) => Heard { id, ..before.swap_remove(at) },
                    None => Heard { id, port, control: None, controls: 0 },
                }
            })
            .collect();
        router.replace(routing, |routed| Self::deliver(parts, pressed, timing::now_us(), routed));
    }
}

/// What the machine has, and how each source fares: the port it is on, or why it has none.
#[derive(Default)]
struct Board {
    ports: Vec<String>,
    sources: Vec<(Port, Result<String, String>)>,
}

/// The inputs of the routing in use, followed for as long as the program runs.
pub struct Inputs {
    desk: Arc<Mutex<Desk>>,
    board: Arc<Mutex<Board>>,
    wake: Sender<Sender<()>>,
}

fn lock<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Inputs {
    /// Routes nothing until [`Inputs::replace`]. `pressed` gets what the footswitches ask
    /// for.
    pub fn start(pressed: Sender<Pressed>, stats: Arc<Stats>) -> Self {
        let desk = Desk { router: Router::default(), heard: Vec::new(), parts: Vec::new(), pressed, stats };
        let (desk, board) = (Arc::new(Mutex::new(desk)), Arc::new(Mutex::new(Board::default())));
        let (wake, woken) = mpsc::channel();
        let (its_desk, its_board) = (desk.clone(), board.clone());
        std::thread::spawn(move || follow(&its_desk, &its_board, &woken));
        Self { desk, board, wake }
    }

    /// Where the part (from 0) gets its messages from now on. Parts are added in order.
    pub fn set_part(&self, part: usize, input: PartInput) {
        let mut desk = lock(&self.desk);
        match desk.parts.get_mut(part) {
            Some(held) => *held = input,
            None => desk.parts.push(input),
        }
    }

    /// Routes by this from now on. Back when the ports it does without are closed and those it
    /// needs were tried.
    pub fn replace(&self, routing: Routing) {
        lock(&self.desk).replace(routing);
        let (done, wait) = mpsc::channel();
        if self.wake.send(done).is_ok() {
            wait.recv().ok();
        }
    }

    /// `ports`: the inputs there are, with what to write into a routing. `inputs`: each source of
    /// the routing in use, with its port or why it has none.
    pub fn describe(&self) -> (Value, Value) {
        let sources: Vec<(String, Port)> =
            lock(&self.desk).heard.iter().map(|h| (h.id.clone(), h.port.clone())).collect();
        let board = lock(&self.board);
        let ports = board.ports.iter().map(|name| json!({ "name": name, "match": lasting_name(name) }));
        let bluetooth = cfg!(feature = "ble").then(|| json!({ "name": "Bluetooth", "match": BLE }));
        let inputs = sources.iter().map(|(id, port)| {
            let (name, problem) = match board.sources.iter().find(|(p, _)| p == port) {
                Some((_, Ok(name))) => (Some(name), None),
                Some((_, Err(e))) => (None, Some(e)),
                None => (None, None),
            };
            json!({ "id": id, "port": name, "problem": problem })
        });
        (ports.chain(bluetooth).collect(), inputs.collect())
    }

    /// The last control change of each source: `{ id, cc, value, count }`.
    pub fn activity(&self) -> Value {
        let desk = lock(&self.desk);
        let of = |h: &Heard| {
            h.control.map(|(cc, value)| json!({ "id": h.id, "cc": cc, "value": value, "count": h.controls }))
        };
        desk.heard.iter().filter_map(of).collect()
    }
}

enum Link {
    Port {
        name: String,
        _connection: MidiInputConnection<()>,
    },
    #[cfg(feature = "ble")]
    Ble {
        /// The device's name, or why there is none.
        state: Arc<Mutex<Result<String, String>>>,
        _handle: crate::ble::BleHandle,
    },
}

struct Open {
    port: Port,
    link: Link,
}

impl Open {
    fn port_name(&self) -> Option<&str> {
        match &self.link {
            Link::Port { name, .. } => Some(name),
            #[cfg(feature = "ble")]
            Link::Ble { .. } => None,
        }
    }

    fn state(&self) -> Result<String, String> {
        match &self.link {
            Link::Port { name, .. } => Ok(name.clone()),
            #[cfg(feature = "ble")]
            Link::Ble { state, .. } => lock(state).clone(),
        }
    }
}

fn follow(desk: &Arc<Mutex<Desk>>, board: &Mutex<Board>, woken: &Receiver<Sender<()>>) {
    let mut open: Vec<Open> = Vec::new();
    let mut waiting: Vec<Sender<()>> = Vec::new();
    loop {
        let wanted: Vec<(String, Port)> = lock(desk).heard.iter().map(|h| (h.id.clone(), h.port.clone())).collect();
        // Never closed with the desk locked: closing waits for the input's thread, which may want it.
        open.retain(|o| wanted.iter().any(|(_, port)| *port == o.port));
        let names = crate::engine::midi_ports();
        let unplugged = |o: &mut Open| o.port_name().is_some_and(|name| !names.iter().any(|n| n == name));
        for gone in open.extract_if(.., unplugged) {
            say!("midi: {} unplugged", gone.port_name().unwrap_or_default());
            lock(desk).lost(&gone.port);
        }
        let mut sources = Vec::new();
        for (id, port) in &wanted {
            let state = match open.iter().find(|o| o.port == *port) {
                Some(o) => o.state(),
                None => {
                    let taken: Vec<&str> = open.iter().filter_map(Open::port_name).collect();
                    let link = match bluetooth(&port.name) {
                        Some(name) => connect_ble(port, name, desk),
                        None => connect(port, &taken, desk.clone()),
                    };
                    link.and_then(|link| {
                        let opened = Open { port: port.clone(), link };
                        let state = opened.state();
                        if let Ok(name) = &state {
                            say!("midi: {id} is {name}");
                        }
                        open.push(opened);
                        state
                    })
                }
            };
            sources.push((port.clone(), state));
        }
        {
            let mut board = lock(board);
            for ((id, _), (port, state)) in wanted.iter().zip(&sources) {
                let told = board.sources.iter().any(|(p, s)| p == port && s == state);
                if let (Err(e), false) = (state, told) {
                    say!("midi: {id}: {e}");
                }
            }
            *board = Board { ports: names, sources };
        }
        for done in waiting.drain(..) {
            done.send(()).ok();
        }
        match woken.recv_timeout(if wanted.is_empty() { RECHECK_IDLE } else { RECHECK }) {
            Ok(done) => waiting.push(done),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Opens the first port of that name which no other source has.
fn connect(wanted: &Port, taken: &[&str], desk: Arc<Mutex<Desk>>) -> Result<Link, String> {
    let mut midi = MidiInput::new("dw-sound").map_err(|e| e.to_string())?;
    midi.ignore(Ignore::All);
    let (port, name) = midi
        .ports()
        .into_iter()
        .filter_map(|p| midi.port_name(&p).ok().map(|name| (p, name)))
        .find(|(_, name)| name.to_lowercase().contains(&wanted.name) && !taken.contains(&name.as_str()))
        .ok_or_else(|| match wanted.twin {
            0 => "not plugged in".to_string(),
            _ => "only one of this kind is plugged in".to_string(),
        })?;
    let mut stamps = timing::StampMap::new();
    let from = wanted.clone();
    let connection = midi
        .connect(
            &port,
            "dw-sound-routed",
            move |stamp, message, _| {
                let at = stamps.map(timing::now_us(), stamp);
                if let Some(msg) = packed(message) {
                    lock(&desk).message(&from, at, msg);
                }
            },
            (),
        )
        .map_err(|e| e.to_string())?;
    Ok(Link::Port { name, _connection: connection })
}

/// `Some(name)` if the port means a Bluetooth device; the name is empty for any.
fn bluetooth(port: &str) -> Option<&str> {
    if port == BLE {
        return Some("");
    }
    port.strip_prefix(BLE)?.strip_prefix(':').map(str::trim)
}

#[cfg(feature = "ble")]
fn connect_ble(port: &Port, name: &str, desk: &Arc<Mutex<Desk>>) -> Result<Link, String> {
    let state = Arc::new(Mutex::new(Err("looking for it".to_string())));
    let (heard, lost, link) = (desk.clone(), desk.clone(), state.clone());
    let (from, of) = (port.clone(), port.clone());
    let handle = crate::ble::spawn(
        crate::ble::BleOptions { name: Some(name.to_string()).filter(|n| !n.is_empty()), verbose: false },
        move |at_us, message| {
            if let Some(msg) = packed(message) {
                lock(&heard).message(&from, at_us, msg);
            }
        },
        |_, _| {},
        move |now| {
            let was = std::mem::replace(&mut *lock(&link), now.map(String::from).map_err(String::from));
            if was.is_ok() && now.is_err() {
                lock(&lost).lost(&of);
            }
        },
    );
    Ok(Link::Ble { state, _handle: handle })
}

#[cfg(not(feature = "ble"))]
fn connect_ble(_: &Port, _: &str, _: &Arc<Mutex<Desk>>) -> Result<Link, String> {
    Err("this program was built without Bluetooth".into())
}

/// A channel message in one word; nothing else is routed.
fn packed(message: &[u8]) -> Option<u32> {
    let status = *message.first().filter(|s| (0x80..0xf0).contains(*s))?;
    let byte = |i: usize| u32::from(message.get(i).copied().unwrap_or(0));
    Some(u32::from(status) | byte(1) << 8 | byte(2) << 16)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rtrb::{Consumer, RingBuffer};

    fn routing(sources: &[(&str, &str)], player: &str) -> Routing {
        let sources: Vec<Value> = sources.iter().map(|(id, port)| json!({ "id": id, "port": port })).collect();
        Routing::from_value(json!({ "version": 1, "sources": sources, "parts": [{ "player": player }] })).unwrap()
    }

    fn drained(queue: &mut Consumer<TimedMidi>) -> usize {
        std::iter::from_fn(|| queue.pop().ok()).count()
    }

    #[test]
    fn a_bluetooth_device_is_a_port_too() {
        assert_eq!(
            [bluetooth("ble"), bluetooth("ble:widi"), bluetooth("ble: jack")],
            [Some(""), Some("widi"), Some("jack")]
        );
        assert_eq!([bluetooth("blemidi"), bluetooth("ewi5000")], [None, None]);
        assert_eq!((packed(&[0xb0, 2, 90]), packed(&[0xf8]), packed(&[])), (Some(0x5a_02b0), None, None));
    }

    #[test]
    fn inputs_follow_a_new_routing_and_are_known_by_their_port() {
        let (pressed, buttons) = mpsc::channel();
        let mut desk = Desk {
            router: Router::default(),
            heard: Vec::new(),
            parts: Vec::new(),
            pressed,
            stats: Arc::new(Stats::default()),
        };
        let (queue, mut played) = RingBuffer::new(8);
        let panic = Arc::new(AtomicU64::new(0));
        desk.parts.push(PartInput { queue, panic: panic.clone() });
        let port = |name: &str, twin| Port { name: name.into(), twin };
        let breath = 0xb0 | 2 << 8 | 90 << 16;
        // Two controllers of the same kind are told apart.
        desk.replace(routing(&[("left", "EWI"), ("right", "EWI")], "right"));
        desk.message(&port("ewi", 0), 0, breath);
        assert_eq!(drained(&mut played), 0);
        desk.message(&port("ewi", 1), 0, breath);
        assert_eq!((drained(&mut played), desk.heard[1].control, desk.heard[1].controls), (1, Some((2, 90)), 1));
        // Renamed and moved, the input is still the one that plays.
        desk.replace(routing(&[("a", "ewi"), ("b", "ewi"), ("feet", "Pedals")], "b"));
        assert_eq!((panic.load(Ordering::Relaxed), desk.heard[1].controls), (0, 1));
        desk.message(&port("ewi", 1), 0, breath);
        assert_eq!(drained(&mut played), 1);
        // A pedal that no part listens to may be a preset's button.
        let button = 0xb0 | 80 << 8 | 127 << 16;
        desk.message(&port("pedals", 0), 0, button);
        assert_eq!((drained(&mut played), buttons.try_iter().last()), (0, Some(Pressed::Unused(button))));
        // One that is no longer in the routing plays nothing.
        desk.replace(routing(&[("a", "ewi")], "a"));
        desk.message(&port("ewi", 1), 0, breath);
        assert_eq!((drained(&mut played), panic.load(Ordering::Relaxed)), (0, 1));
    }
}
