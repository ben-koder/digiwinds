# EWI4000s patch format

The `ewi` engine is an emulation of the Akai EWI4000s and
keeps its sounds in that instrument's 206-byte program format. A sound document carries such a
patch, and a bank file of an EWI can be loaded as sounds (`--bank`). DigiWinds does not talk to
the instrument itself. New sounds are better made for the [synth engine](synth-engine.md).

DigiWinds is not affiliated with or endorsed by Akai. Product names are trademarks of their owners.
Akai's factory sounds are not part of this project.

The layout was derived from the official reference manual, factory dumps (Akai data, not
distributed) and independent reconstruction. `EwiPatch` in `digiwinds-core` is the
executable version of this document.

## Program numbering

The player sees programs `0..=99`. A patch stores a different, internal number:

| Display | Internal (byte 5) |
|--------:|------------------:|
| 0 | 99 |
| 1 | 0 |
| 2 | 1 |
| 99 | 98 |

Use `DisplayProgram` and `InternalProgram`, never a bare number. A factory bank file is
in *internal* order, so display program `0` is its last patch.

## Patch blob (206 bytes)

Factory header observed on every program:

```text
F0 47 64 7F 00 <internal> 45 34 6B 09 26 06 <32-byte name> ... F7
```

| Offset | Size | Field |
|-------:|-----:|---|
| 0 | 4 | Header `F0 47 64 7F` |
| 4 | 1 | Mode: `0x00` store, `0x20` edit |
| 5 | 1 | Internal program `0..=99` |
| 6 | 6 | Fillers (factory: `45 34 6B 09 26 06`) |
| 12 | 32 | Space-padded ASCII name |
| 44 | 21 | Osc 1 |
| 65 | 21 | Osc 2 |
| 86 | 15 | Osc filter 1 |
| 101 | 15 | Osc filter 2 |
| 116 | 15 | Noise filter 1 |
| 131 | 15 | Noise filter 2 |
| 146 | 6 | Anti-alias NRPN + switch/cutoff/key follow |
| 152 | 6 | Noise NRPN + time/breath/level |
| 158 | 13 | Misc NRPN + bend/bite/links/formant/xfade/trigger/chorus |
| 171 | 6 | Amp NRPN + bite tremolo/amp/octave level |
| 177 | 12 | Chorus |
| 189 | 8 | Delay |
| 197 | 8 | Reverb |
| 205 | 1 | `F7` |

Each subsection starts with a stored NRPN prefix of three bytes: `lsb`, `msb`, `offset`. Factory prefixes:

| Block | Prefix |
|---|---|
| Osc 1 | `40 12 00` |
| Osc 2 | `41 12 00` |
| Osc filter 1 | `48 0C 00` |
| Osc filter 2 | `49 0C 00` |
| Noise filter 1 | `4A 0C 00` |
| Noise filter 2 | `4B 0C 00` |
| Anti-alias | `4F 03 00` |
| Noise | `50 03 00` |
| Misc | `51 0A 00` |
| Amp | `58 03 00` |
| Chorus | `70 09 00` |
| Delay | `71 05 00` |
| Reverb | `72 05 00` |

The prefixes are kept as they are and mean nothing to the engine.

## Values

All values are 0 to 127 unless listed here. The names and ranges the designer offers are
in [params.rs](../crates/digiwinds-app/src/params.rs).

| Block | Field | Stored as |
|---|---|---|
| Oscillator | Octave | -2 to +2, plus 62 |
| Oscillator | Semitone | -12 to +12, plus 52 |
| Oscillator | Fine | 14 to 114 |
| Filter | Mode | 0 low-pass, 1 high-pass, 2 band-pass, 3 notch, 4 off |
| Filter | Cutoff | 36 to 124 |
| Filter | Q | 5 to 127 |
| Filter | Key follow | 52 to 88 |
| Misc | Bend range | 0 to 12 |
| Misc | Filter link | 1 only, linked, both |
| Misc | Formant | off, woodwind, strings |
| Misc | Key trigger | single, multi |
| Reverb | Time | 10 to 50 |
| Reverb | Damp | 54 to 74 |

## Bank files

* **Concatenated `.syx`:** exactly N × 206 bytes, each patch `F0 47 64 ... F7`.
* **Akai `.bnk`:** an IFF-like `FORM` / `BANK` / `SHDR` container. The patches start
  8 bytes after the first `BODY` marker (`BODY` and 4 size bytes).
