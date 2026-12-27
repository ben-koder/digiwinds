# User guide

Playing with DigiWinds. Making and fitting sounds with the command line tool is in [lab.md](lab.md).

* [Start](#start)
* [Playing](#playing)
* [Sounds and versions](#sounds-and-versions)
* [The web app and phone access](#the-web-app-and-phone-access)
* [Presets](#presets)
* [Two players and pedals](#two-players-and-pedals)
* [Tuning](#tuning)
* [Control from another program](#control-from-another-program)
* [Whose sound is it](#whose-sound-is-it)
* [What has been checked, and known limits](#what-has-been-checked-and-known-limits)

## Start

A release package is started as it is ([packaging notes](../packaging/README.md)). From source:

```sh
cargo run --release -p digiwinds-native --bin dw-sound    # --help lists the options
```

Linux builds need `pkg-config` and the ALSA, PipeWire and libclang development packages.

`dw-sound` opens a keyboard console in the terminal (`--plain` for log output only) and serves a
control port on 7878. A release build also serves the [web app](web-app.md) there.

To try DigiWinds without installing anything, use the [browser demo](https://ben-koder.github.io/digiwinds/).

## Playing

**Controller.** Plug in a MIDI wind controller, or start with `--ble <name>` for Bluetooth MIDI.
With the input on *Automatic*, a cable goes before Bluetooth and is taken up when plugged in. Choose
the controller model under **Setup, Controller** (web app) or `F5` (console); there a monitor shows
what arrives and a calibration measures your breath and bend. For a Roland Aerophone see
[its page](aerophone-ae30.md).

**Sound output.** The output, its buffer and the controller are chosen under **Setup, Signal** or on
the console's Devices screen (`F4`). The buffer is automatic: it starts small and grows where the
output needs it. A size you choose is kept, with a count of dropouts to show where the limit is.

**The console.** `F1` play, `F2` effects, `F3` presets, `F4` devices, `F5` controller; `?` shows the
keys. On the play screen:

| Keys | Does |
|---|---|
| ↑ ↓, PgUp, PgDn | Choose the instrument |
| ← → | Choose the engine |
| `/` | Next version of the instrument |
| Space | Play a short note |
| `+` `-` | Volume |
| `r`, `t` then Enter | Record a take; play the newest one |
| Esc | Silence everything |

A game controller works too: shoulder buttons change screen, triggers the volume.

**Takes.** A take records what you played, and can be played again with any sound. `dw-sound` keeps
them in `takes` in its data directory (`~/.local/share/digiwinds`, or `%LOCALAPPDATA%\digiwinds`);
the page keeps them until it is closed, unless you save them.

**A box of its own.** `dw-sound --appliance` starts with nothing plugged in and uses what comes.
[appliance/](../appliance/README.md) makes system images for a Raspberry Pi 5 / 500 and for PC
handhelds that boot straight into it.

## Sounds and versions

There are five engines: `synth`, `spectral`, `waveguide`, `hybrid` and `ewi`
([architecture](architecture.md#engines)). The sounds that come with DigiWinds are
[documents](../sounds/README.md): a standard set, and alternatives for some of them. Sounds with the
same `family` are versions of one instrument. The console lists them under it, and `/` goes to the
next one while you play. The web app shows them on the **Sounds** page. Changing engines returns to
the version you played there.

A sound of your own is a file in the `sounds` folder of the configuration directory
(`~/.config/digiwinds/sounds`, or `%APPDATA%\digiwinds\sounds`). It is read when `dw-sound` starts;
`--sounds <folder>` adds another folder. Make one in the web app's designer or with
[`dw-lab`](lab.md).

A bank of EWI4000s programs you own can be loaded with `--bank <file.syx>`. Akai's factory bank is
not part of DigiWinds.

## The web app and phone access

`dw-sound` serves the app at <http://127.0.0.1:7878> while it runs. To let the page change things,
open the link that `dw-sound --web-link` prints.

To use a phone or tablet on the same network, start `dw-sound --lan`, open the page on the computer
and choose **Setup, Connection, Open on another device**. It shows a code to scan (`dw-sound --lan
--web-link` shows it in the terminal). The sound still comes from the computer. The connection is not
encrypted and whoever has the code can change everything: use it on a network you trust. Details are
in [web-app.md](web-app.md#network-and-security).

## Presets

A preset brings settings back at one press: the sound, the effects, glide, pitch bend, tuning,
volume and the octave below. Each of them can also be left alone (`*`), so one preset changes only
the effects and another only the sound. Set everything as you want it and press **Capture** on the
Play page, or `c` on the console's Presets screen (`F3`). A new preset holds the sound, the effects
and the glide until you choose otherwise.

A preset is used by its button, by a digit on the computer's keyboard (Alt and the digit in the
console), or by a MIDI button or pedal: press **Learn**, then the pedal. That can be a control
change or a program change, but not one that playing needs, such as breath. Two more pedals can
step to the next and the previous preset, and so do the shoulder buttons of a handheld while it
shows the web app. `dw-sound` keeps presets in `presets.json` in its configuration directory; the
instrument in the page keeps them in the browser. In the web app they can also be saved to a file
and opened from one.

## Two players and pedals

`dw-sound` plays up to two parts from several MIDI inputs. In the web app, under **Setup, Players
and pedals**, name the inputs, say who plays which part, and let **Learn** find a pedal's number. It
takes effect while you play and is used again at the next start (`routing.json` in the
configuration directory; `--in` or `--ble` go before it for one run).

The same as a file, for `dw-sound --routing duet.json`; changes made in the web app then go to that
file. Each source names part of a port's name:

```json
{
  "version": 1,
  "sources": [
    { "id": "reed", "port": "AE-30" },
    { "id": "ewi", "port": "EWI" },
    { "id": "feet", "port": "Pedals" }
  ],
  "parts": [
    { "player": "reed", "sounds": ["flute", "clarinet"],
      "bend": [{ "source": "feet", "cc": 11, "semitones": 2 }],
      "gain": { "source": "feet", "cc": 7 },
      "nextSound": { "source": "feet", "cc": 64 } },
    { "player": "ewi", "sounds": ["waveguide:clarinet"] }
  ]
}
```

A part starts on its first sound and the footswitch steps through the list. Unplugging a player
silences only that part; unplugging pedals removes only what they added. In the console `p 2` shows
the second part. A Bluetooth device is named with `"port": "ble:<part of the name>"`, or `"ble"` for
any. Two controllers of the same kind are told apart only by the order in which the system lists
them. With `"breath": "<source>"` a part takes its breath from another input than its keys.

## Tuning

A = 440 Hz and equal temperament unless you choose otherwise: any reference from 380 to 480 Hz, and
Pythagorean, quarter-comma meantone, Werckmeister III, Vallotti or just intonation laid out from any
note. A keeps its pitch in all of them. Set it under **Adjust, Tuning** in the web app, at the end
of the `F5` screen of the console, or with the message below. It holds for every sound, is kept with
the setup of the part, and goes into takes.

## Control from another program

`dw-sound` serves a WebSocket on `127.0.0.1:7878`. A client is told the current state as `state`
messages, then what changes. Changing anything takes the token in `control-token` in the
configuration directory:

```json
{ "type": "auth", "token": "…" }
{ "type": "instrument", "id": "waveguide:flute", "requestId": 1, "revision": 3 }
{ "type": "tuning.set", "values": { "a4": 415, "temperament": "meantone", "root": 2 } }
```

With `revision`, a change is refused if the sound changed since the client saw it. `--open-control`
drops the token for programs on this machine. All messages are listed in
[protocol.rs](../crates/digiwinds-app/src/protocol.rs). In the browser, the designer also offers
[`window.digiwinds`](web-app.md#scripting-windowdigiwinds).

## Whose sound is it

A sound document can say what it was made from, who made it and under which licence others may use
it: `origin`, `credits` and `license`, preferably an [SPDX identifier](https://spdx.org/licenses/).
The designer has fields for them, and `dw-lab export`, `fork` and `fit` take `--origin`,
`--credits` and `--license`. Copies keep them, and a copy of a built-in sound names it.

## What has been checked, and known limits

Automated tests cover the engines, the session, takes, the protocol with real sockets, and that the
audio callback does not allocate. Much of the rest has been checked in software only:

* **By ear and on hardware**, only in part. Many sounds and options, the alternatives among them,
  have been judged by measurements and not by players.
* **Not tried with the real thing:** preset pedals, two instruments or two players at once,
  calibration with a real controller, a phone as the second device, and browser MIDI with a
  controller. The web app has no automated tests of its own.
* **Latency and long runs** on real hardware are not measured. To see what your machine manages, run
  `dw-lab load --paced --busy --effects` ([lab.md](lab.md#load)).
* **The system images** are tested in part; see [their list](../appliance/README.md#what-has-been-tested).
* **Windows ASIO** builds compile and link but are not run against a driver automatically.
