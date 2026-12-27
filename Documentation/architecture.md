# Architecture

DigiWinds is a playable wind instrument first and a workshop for making instruments second. One
render implementation serves the live program, the web page and the offline tools, so what is
designed and measured is what is played.

## Crates

| Crate | What it holds | Depends on |
|---|---|---|
| [digiwinds-core](../crates/digiwinds-core/) | Sound engines, the performance model, rendering, analysis and fitting. No device, screen or file | |
| [digiwinds-app](../crates/digiwinds-app/) | Sound library and documents, takes, presets, routing, settings, the session and the control protocol | core |
| [digiwinds-console](../crates/digiwinds-console/) | The keyboard console: a state machine and a ratatui view, with no terminal or transport of its own | core, app |
| [digiwinds-native](../crates/digiwinds-native/) | `dw-sound`: audio streams, MIDI and Bluetooth MIDI, scheduling, the WebSocket server | core, app, console |
| [digiwinds-web](../crates/digiwinds-web/) | The same session, synth and console as a WebAssembly module | core, app, console |
| [digiwinds-lab](../crates/digiwinds-lab/) | `dw-lab`: offline jobs that print JSON | core, app |

The web app in [apps/web](../apps/web/) is Angular around the WebAssembly module or a WebSocket;
see [web-app.md](web-app.md).

## Data flow

```text
 MIDI / BLE ──► input thread: stamp, route ──► queue ──┐
                                                       v
 console ─┐                                   ┌──── Stage (audio callback) ────┐
 WebSocket├─► Session (the only writer) ─────►│ MidiAdapter ─► Part ─► Renderer │─► audio device
 web page ┘        │        ▲                 └────────────────┬───────────────┘
                   │        └──────── receipts, capture ───────┘
             library, settings, takes
```

* **Session** ([session.rs](../crates/digiwinds-app/src/session.rs)) is the one writer of musical
  state. Clients send requests and read snapshots. It prepares sounds off the audio thread, hands
  them over, and learns from receipts what is really playing.
* **Stage** ([stage.rs](../crates/digiwinds-app/src/stage.rs)) is what runs in the audio callback,
  without the device: the MIDI adapter, the renderer and the lock-free queues to the session.
* **MIDI adapter and part** ([perform/](../crates/digiwinds-core/src/perform/)) are the musical
  boundary. The adapter turns channel messages into typed values: key down and up, breath, bend,
  glide, expression. Nothing after it sees controller numbers or calibration. The part holds the
  keys, the sounding key and the latest values.
* **Renderer** ([render.rs](../crates/digiwinds-core/src/render.rs)) runs one part through its
  voice, the effects and the output limiter. Live and offline hosts both drive it.
* **Parts.** There are up to two, each with its own session, queue, timing and saved setup. A
  routing file says which MIDI input plays which, and what pedals add
  ([routing.rs](../crates/digiwinds-app/src/routing.rs)). Their sum goes through the same limiter.

## Timing and the real-time contract

**Event time.** Every MIDI event carries the time it happened, on the program's monotonic clock.
The audio callback maps that clock to sample frames and places each event where its time plus one
playout delay falls ([timing.rs](../crates/digiwinds-native/src/timing.rs)). The delay is the same
for all events, so latency is constant and the spacing between events is kept, whatever the buffer
size or the batching of the transport. By default it is found automatically: raised at once when
events arrive late, lowered slowly. A late event is applied as soon as possible and counted.

**Control grid.** Sound advances in control ticks of 16 frames. A value takes effect at the next
tick, never earlier. The renderer carries the tick across calls, so audio depends on the events and
their frames, not on how the host slices time. This is not sample-accurate synthesis.

**In the audio callback** nothing allocates, frees, locks, waits, logs or touches files or the
network. Voices arrive prepared and go back to the session to be dropped. Queues are bounded.
Panic is a counter beside the queues, so it works when they are full.
[no_heap.rs](../crates/digiwinds-app/tests/no_heap.rs) checks the allocation rule.

**Devices.** One supervisor thread owns the audio stream and MIDI inputs
([engine.rs](../crates/digiwinds-native/src/engine.rs)). A changed or lost device means a restart of
the stream and the same wanted setup applied again. Held notes are never brought back. On Linux the
sound, MIDI and Bluetooth threads ask for real-time priority
([rt.rs](../crates/digiwinds-native/src/rt.rs); see [packaging](../packaging/README.md)).

The page runs session and stage together in an AudioWorklet, where preparing a sound does allocate
on the audio thread.

## Engines

Five engines, all rendered through the same `Renderer`
([instrument/](../crates/digiwinds-core/src/instrument/)):

| Engine | What it is |
|---|---|
| `synth` | An electronic instrument made for wind players: layers, filters, a modulation matrix ([synth-engine.md](synth-engine.md)) |
| `spectral` | Harmonics and noise fitted to recordings |
| `waveguide` | Physical models: reed, double reed, lips or jet on a tube |
| `hybrid` | A waveguide and a spectral half of one note |
| `ewi` | Emulation of the Akai EWI4000s synth and its [patches](ewi4000s-patch-format.md), with extensions |

The theory and fitting of the modelled engines are in
[modeling-theory-and-fitting.md](modeling-theory-and-fitting.md).

**Performance values.** Pitch is in fractional semitones. Breath is a calibrated 0..1 and is valid
with no key held, because its history before a note decides the attack. Bend is normalised; the
part turns it into semitones with the player's range or the sound's own. Key velocity is kept but
is not breath. A new key before the old one is released is a slur.

**Changing sound.** A new sound is prepared, then takes over at once with a short decay of the old
one, or, if the player chose so, at the next rest.

## Sound documents

One sound is one tagged JSON document
([document.rs](../crates/digiwinds-app/src/document.rs)): id, name, model and version, every
parameter, and optionally family, origin, credits and licence. A document holds all parameters, so
a new default cannot change a saved sound. Loading is parse, migrate, validate, resolve; unknown
or out-of-range values are errors that name the field. Writes are atomic.

The sounds that come with DigiWinds are documents in [sounds/](../sounds/README.md), built into the
programs. No instrument is written in the program. A library entry has a stable string id and a
small handle for the audio thread.

## Takes and persistence

A take ([take.rs](../crates/digiwinds-app/src/take.rs)) is a JSON-lines file with two records of
the same playing: the raw MIDI with times in microseconds, and the events the part received, at the
frames where they took effect. The first can be replayed through changed controller settings, the
second through a changed sound.

Settings, presets, routing and each part's setup are small JSON files in the configuration
directory; takes are in the data directory
([settings.rs](../crates/digiwinds-app/src/settings.rs)). A damaged file falls back to safe values.

## Control protocol

There is one message protocol, the same whether the sessions live in `dw-sound` or in a web page
([protocol.rs](../crates/digiwinds-app/src/protocol.rs), where every message is listed). State is
published as named signals (`part1.sound`, `part1.settings`, `meters`, `library`, `presets`, …). A
client is told everything when it connects and then only what changed. It changes nothing by
itself: it sends commands, optionally with the sound revision it saw, and is refused if the sound
has changed since.

`dw-sound` serves it as a WebSocket with authentication
([control.rs](../crates/digiwinds-native/src/control.rs); rules in
[web-app.md](web-app.md#network-and-security)). A slow client is dropped, never waited for.
