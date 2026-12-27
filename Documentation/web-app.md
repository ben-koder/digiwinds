# The web app

The web app plays DigiWinds in a browser and designs sounds. A hosted demo that runs entirely in
the browser is at <https://ben-koder.github.io/digiwinds/>. The code is in
[apps/web](../apps/web/) (Angular) and [digiwinds-web](../crates/digiwinds-web/) (WebAssembly).

The keyboard console stays the player's own surface. The app does what a terminal does badly, runs
where a terminal cannot, and can show the same console.

## Pages

A frame around the pages holds what is needed at any moment: volume, the breath, record, silence,
keys to play on, and whom the page controls.

| Page | For | What it holds |
|---|---|---|
| Play | On stage | The sound, large; presets as big buttons; effects, glide, pitch bend, volume |
| Sounds | Choosing | All instruments, their versions, search, where a sound comes from |
| Adjust | Trying settings out | Effects, glide and bend, tuning |
| Listen | Exploring | Three [pieces](../demos/README.md) with a band, and your takes |
| Design | Building a sound | Parameters, comparison and measures, origin and licence |
| Setup | Getting it to work | Signal path and devices, controller, players and pedals, connection, preferences |
| Console | Keyboard and gamepad | The keyboard console, also full screen |

The layout works in a desktop window, on a handheld screen (853 by 480 points) and on a phone held
upright. It is dark unless chosen otherwise.

While the page is shown it keeps the screen from going to sleep (**Setup, Preferences**). Browsers
allow that only on HTTPS and `localhost`: a phone that opens a `dw-sound` over the network by its
address sleeps as it is set to.

## Two backends, one protocol

```text
                     web app (pages, designer, console view)
                                  |  one message protocol
                   +--------------+---------------+
                   |                              |
          in the page (wasm)               dw-sound (WebSocket)
          session and stage in             the session the console
          an AudioWorklet                  uses; audio and MIDI
                                           on that machine
```

The sessions own all state and publish it as named signals; the app holds each as an Angular
signal and sends commands ([protocol.rs](../crates/digiwinds-app/src/protocol.rs)). When the app
starts it asks for `dw-sound.json`. Served by `dw-sound`, it controls that program; anywhere else
it plays by itself. The Connection page can switch.

**In the page**, session and stage live in the AudioWorklet and are reached by messages. This needs
no shared memory, so any static host works, without special response headers. The price: preparing
a new sound allocates on the audio thread and may click. That is fine for a demo, not for
performing. Presets are kept in the browser; designed sounds and takes are gone when the page
closes unless you save them. There are no audio device or routing settings.

**MIDI and sound in the page** need HTTPS or `localhost`. Safari has no Web MIDI; there the page is
played with the computer keyboard or the on-screen keys.

The keys are played by a simulated player, which gives them tongue, breath and vibrato: low on a
key is loud, and sliding to the next one slurs.

**The console** is not forwarded as terminal bytes. It is a state machine that runs in the page as
wasm, for both backends: it follows the signals, draws a grid of cells and turns keys and taps into
commands. Each device has its own screen; the musical state stays in the session.

## Pieces

`demo.play` starts a piece in the part. The simulated player reads the lead and plays it on the
part's own voice; the band has voices of its own.

* A new instrument comes in with the next note, or after a quarter of a second, and the lead moves
  to the octave that suits it.
* The lead stays as loud as the band expects; the *Band* slider sets the balance.
* Whoever plays takes the tune while the band goes on. The lead returns after two seconds of
  silence.

## The designer

A **draft** is a copy of a sound, held by the session. It plays live, beside the original for
comparison. Built-in sounds are never changed, and what is remembered for the next start is the
original. The draft's parameters and ranges come in the `design` signal, so both backends and
several clients show the same thing.

Rendering and measuring run in Web Workers with their own wasm instances, also when `dw-sound` is
the backend, so they do not disturb playing.

* **Recordings.** A recording is compared note by note, matched with the take that was played.
  Without a take, the recording's notes are played at one breath pressure, which counts slurred
  notes as one and is only a rough comparison.
* **Judge the whole sound** makes the card of `dw-lab score` for the draft and the original: how
  they answer breath, slurs and repeats, and with a recording how close tone and attacks are.
* **Compare variants** renders the draft with one or two parameters varied, up to 100 variants on up
  to four workers, plots any two measures against each other and marks the variants that no other
  beats in every measure. Variants can be played in random order without their names. For more
  parameters, or a job that must survive the page, use [`dw-lab sweep`](lab.md).

Saving downloads a sound document. To play it in `dw-sound`, put it in the `sounds` folder of the
configuration directory. There is no undo beyond reverting to the original.

## Scripting: `window.digiwinds`

The designer's operations are also plain data for a script or an AI that drives the browser: open a
sound, set values, give a recording, measure, check stability, sweep, listen. Every call returns a
promise, and `digiwinds.help` lists them.

```js
await digiwinds.open('synth:dw-lyric-reed');
await digiwinds.set({ 'layer1.cutoff_hz': 600 });
const { measures } = await digiwinds.measure();
```

A program does not hear the result. Measures guide; the player decides.

## Served by dw-sound

```sh
scripts/build-web.sh
cargo run --release -p digiwinds-native --bin dw-sound --features web
```

Release builds carry the app inside `dw-sound`, served on the port of its WebSocket, by default
<http://127.0.0.1:7878>. The page and the socket then have one origin. A page from a public host
cannot simply connect to a local program, so control of `dw-sound` is through the page it serves.

For development:

```sh
cd apps/web
npm install
npm start          # http://localhost:4200
npm run build      # static files in dist/web/browser
```

This needs Node 22.12 or later and the Rust target `wasm32-unknown-unknown`. `node
scripts/measure.mjs` compares the WebAssembly renders with the native ones and times them.

Colours, sizes and type are in [apps/web/src/styles](../apps/web/src/styles/). The console uses the
same three signal colours ([theme.rs](../crates/digiwinds-console/src/theme.rs)). The typeface,
Archivo (SIL Open Font License), is served with the page.

## Network and security

* **Local by default.** `dw-sound` listens on `127.0.0.1`, and only pages from this machine may
  connect.
* **Changing anything needs the token** in `control-token` in the configuration directory. `dw-sound
  --web-link` prints a link that carries it after `#`; the page takes it from the address bar and
  keeps it. `--open-control` drops the requirement for programs on this machine.
* **Other devices** need `dw-sound --lan`, which listens on the network for that run. Such a client
  must show the token before it is told anything, must come from a private address, and may only be
  a page from the address it connects to. Their number is limited apart from local clients.
* **The QR code.** **Setup, Connection, Open on another device** (or `dw-sound --lan --web-link`)
  shows it to those who already have the token. Whoever has the code can change everything.
* **A trusted network.** `--trust 10.0.0.0/24` lets that private network in without the token, for a
  box with a wireless network of its own ([appliance](../appliance/README.md)).
* **No encryption.** It is plain HTTP: anyone who can watch the network can read the token. Use a
  network you trust. Deleting `control-token` and restarting makes old links useless.

If a phone finds nothing, the computer's firewall may be blocking port 7878.
