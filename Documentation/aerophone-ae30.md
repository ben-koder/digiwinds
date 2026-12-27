# Playing with a Roland Aerophone AE-30

Practical notes on connecting an AE-30 to DigiWinds and on what it sends. They were observed on one
instrument with Linux (BlueZ and ALSA); other firmware versions may behave differently.

DigiWinds is not affiliated with, endorsed by or supported by Roland. Product names are trademarks
of their owners.

## Set up the instrument

In the instrument's menu:

| Setting | Value | Why |
|---|---|---|
| `MIDI CONTROL` | On | Linear breath on CC 2, the thumb pad separately on CC 1 |
| `MIDI Speed` | 1 ms | Finest timing |
| `MIDI Velocity` | Tongued | Velocity then says how the note was tongued |
| `Bluetooth` | On | Only for a wireless connection |

Controller assignments belong to the instrument's *scene*, so another scene may send other messages.
If you also transpose on the instrument, do not transpose again in DigiWinds.

In DigiWinds choose the controller model **Roland Aerophone** (**Setup, Controller** in the web app,
or `F5` in the console). The controller monitor there shows what arrives and where it goes.

## USB

Use a data cable; a charge-only cable does not work. The instrument needs its batteries or adapter,
it does not run on USB power. On Linux no driver is needed (`snd-usb-audio` handles it), and it
appears as the MIDI port `AE-30`. With the MIDI input on *Automatic*, `dw-sound` prefers USB to
Bluetooth and follows the cable being plugged in and out.

## Bluetooth

The AE-30 has two Bluetooth functions. **BT Audio** (`AE-30 AUDIO`) plays music from a phone into
the instrument; do not use it here. **Bluetooth MIDI** (`AE-30`) is what DigiWinds uses:

```sh
dw-sound --ble AE-30
```

Quirks:

* **It must be paired.** Without a bond it does not serve its MIDI data. On Linux `dw-sound` pairs
  by itself, without a code, and pairs anew if the instrument has forgotten. On Windows and macOS
  pair in the system settings.
* **Its MIDI characteristic has a short UUID**, the 16-bit `0x6BF3` in place of the standard
  `7772e5db-3868-4112-a1a9-f2669d106bf3`. DigiWinds accepts both. A program that only looks for the
  long form reports that there is no MIDI characteristic.
* **One link at a time.** Close Roland's app on the phone and switch off footswitches or adapters
  that connect to the instrument.
* **A trusted device reconnects by itself** on Linux whenever it is in range, which keeps others out.
* **It sends nothing while it rests**, also no Active Sensing, so silence does not mean a lost link.

To pair by hand with BlueZ, with the instrument on:

```text
bluetoothctl
> agent on
> default-agent
> scan on
> connect <address>
> pair <address>
> disconnect <address>
```

A WIDI adapter on the instrument's MIDI output is an alternative that needs no pairing.

## What it sends

With `MIDI CONTROL` on, on channel 1:

| Message | Meaning |
|---|---|
| Note On / Note Off | Keys; Note On velocity follows the tonguing |
| CC 2 | Breath, linear. **The one DigiWinds uses** |
| CC 11 | The same breath with another curve. Ignored; using both would apply breath twice |
| Pitch Bend | Bite and thumb lever in one stream; they cannot be told apart |
| CC 1 | Thumb pad, 0 to 127 |
| CC 80 / CC 81 | The S1 and S2 buttons, with the factory-style assignment |

With `MIDI CONTROL` off it also sends breath on CC 16, and the thumb pad arrives on CC 65 as a
continuous value. CC 65 usually means portamento on wind controllers; here it does not, so the
Aerophone profile takes no glide from it.

* **Slurs** come as the new Note On before the old Note Off, often with the same time.
* **Breath can dip to zero** around a note change.
* **Over Bluetooth** messages arrive in connection events about 8 ms apart, each with its own time
  stamp. Over USB they come on a 1 ms tick.

## Probes

To see what an instrument or adapter sends:

```sh
cargo run -p digiwinds-native --bin dw-usb -- --name AE-30 --events    # USB
cargo run -p digiwinds-native --bin dw-ble -- --name AE-30 --events    # Bluetooth
```

## Further reading

Roland publishes the owner's manual, parameter guide and MIDI implementation on its support site.
These open-source projects were read for facts about the instrument; no code was copied:

* AerophoneEditor, <https://github.com/ericdano/AerophoneEditor>
* aerophoneCompanion, <https://github.com/wrongwaycorrigan/aerophoneCompanion>
* Holophonor, <https://github.com/Mhsbrian/Holophonor>
