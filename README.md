# DigiWinds

**Wind instruments that answer to your breath.**

DigiWinds is a free software synthesizer for electronic wind controllers, the instruments you
blow into and finger like a saxophone. Flutes, reeds and brass, and synth sounds, shaped by how
you blow. No controller? Play it with your computer's keyboard, or just listen.

### [▶ Try it in your browser](https://ben-koder.github.io/digiwinds/)

Nothing to install and nothing sent anywhere: the instrument runs inside the page. Open
**Listen**, start a piece and switch instruments while it plays.

[![DigiWinds playing a piece, with buttons to change the instrument](Documentation/images/listen.png)](https://ben-koder.github.io/digiwinds/)

## What you can do with it

* **Play** a MIDI wind controller, by cable or Bluetooth, on Linux, Windows or in a browser.
* **Choose** among 89 sounds, from a concert flute to synth leads, and keep your favourites on
  buttons or pedals.
* **Listen** to three pieces played by a simulated player, or take over the tune yourself.
* **Design** your own sounds, and compare them by ear and by measurement.
* **Control** it from a phone or tablet while the computer makes the sound.
* **Build a box** of it: a Raspberry Pi or a PC handheld that starts straight into the instrument.

## Get it

Download from [Releases](https://github.com/ben-koder/digiwinds/releases):

| You have | Take | Then |
|---|---|---|
| Linux PC | `…-linux-x86_64.AppImage` | `chmod +x` it and run it |
| Raspberry Pi (64-bit) | `…-linux-aarch64.AppImage` | the same |
| Windows 10 or 11, 64-bit | `…-windows-x86_64.zip` | unpack, run `dw-sound.exe` |

The program opens a console in the terminal. Open `http://127.0.0.1:7878` for the web app, and
run `dw-sound --web-link` for a link that may change things. Linux needs glibc 2.36 or later with
ALSA and PipeWire libraries; the `.tar.gz` files are for where AppImages do not start. More in the
[user guide](Documentation/user-guide.md) and the [packaging notes](packaging/README.md).

The sounds have been judged mostly by measurement, and much of the hardware support is young.
[What has been checked](Documentation/user-guide.md#what-has-been-checked-and-known-limits) says
where it stands. Reports from players are welcome as issues; pull requests are not accepted for now
([contributing](CONTRIBUTING.md)).

## How it works

One engine core, written in Rust, runs both in the native program and, compiled to WebAssembly,
in the page. Five kinds of sound engine can be played:

| Engine | How it makes the sound |
|---|---|
| Spectral | Harmonics and noise whose balance follows breath and pitch, fitted to recordings |
| Waveguide | A physical model: reed, lips or air jet driving a tube |
| Hybrid | A waveguide attack and behaviour combined with a spectral tone |
| Synth | Layered oscillators, filters, modulation and effects |
| EWI | An emulation of the Akai EWI4000s patch format, for your own bank |

* **Sounds are JSON documents** in [sounds/](sounds/README.md), with versions of an instrument to
  compare while playing.
* **The audio callback does not allocate**, and voices are prepared before they are switched in.
* **Takes** record what you played and render again with any sound, sample for sample.
* **A WebSocket protocol** lets other programs control `dw-sound`
  ([protocol.rs](crates/digiwinds-app/src/protocol.rs)).
* **The lab** (`dw-lab`) renders, compares, sweeps and fits sounds against recordings
  ([lab guide](Documentation/lab.md)).

## Build from source

Linux needs a stable Rust toolchain, `pkg-config` and the ALSA, PipeWire and libclang development
packages.

```sh
cargo run --release -p digiwinds-native --bin dw-sound   # play; --help lists the options
cargo run --release -p digiwinds-lab -- help             # sounds, takes, renders, fits
cargo test --workspace
```

The web app also needs Node 22.12 or later and `rustup target add wasm32-unknown-unknown`:

```sh
cd apps/web
npm install
npm start          # http://localhost:4200
```

`scripts/build-web.sh` followed by `cargo run --release -p digiwinds-native --bin dw-sound
--features web` puts the app inside `dw-sound`. Release packages are made with
`scripts/build-release.sh` ([packaging](packaging/README.md)), system images with
[appliance/](appliance/README.md).

## Documents

| | |
|---|---|
| [User guide](Documentation/user-guide.md) | Playing, presets, two players, tuning, control |
| [Lab guide](Documentation/lab.md) | Making and fitting sounds |
| [Web app](Documentation/web-app.md) | The pages, scripting, network and security |
| [Architecture](Documentation/architecture.md) | Crates, data flow, timing |
| [Theory and fitting](Documentation/modeling-theory-and-fitting.md) | How the instruments are modelled |
| [Synth engine](Documentation/synth-engine.md) | What a synth sound holds |
| [Aerophone](Documentation/aerophone-ae30.md), [EWI4000s patches](Documentation/ewi4000s-patch-format.md) | Notes on controllers and formats |
| [Credits](CREDITS.md) | Whose work this builds on |

## Licence

GNU General Public License, version 3 or later; see [LICENSE](LICENSE). The patched crate in
`third_party/asio-sys` keeps its own Apache-2.0 licence.
