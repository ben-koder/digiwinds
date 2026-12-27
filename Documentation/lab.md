# The lab: making and testing sounds

`dw-lab` does offline jobs on sounds and takes. Every command prints one JSON value, and nothing in
it opens an audio or MIDI device. From source:

```sh
cargo run --release -p digiwinds-lab -- help
```

* [Make a sound of your own](#make-a-sound-of-your-own)
* [Compare many variants (sweep)](#sweep)
* [Check what a machine can play (load)](#load)
* [Stability, registers, score and fit](#stability-registers-score-fit)

A `<sound>` below is a sound id (`flute`, `waveguide:flute`, `synth:dw-lyric-reed`) or a document
file. `--sounds <folder>` adds the documents in a folder, `--bank <file.syx>` the programs of an EWI
bank. Existing files are only overwritten with `--force`.

## Make a sound of your own

```sh
dw-lab export clarinet base.json
dw-lab fork base.json soft.json --id user:soft --set soft_brightness=0.6
dw-lab render testdata/fixtures/phrase.jsonl --sound base.json --out base.wav
dw-lab render testdata/fixtures/phrase.jsonl --sound soft.json --out soft.wav
dw-lab compare base.wav soft.wav
```

Sounds of every engine work this way. `dw-lab params` lists the parameters and their ranges, with
`--model waveguide`, `hybrid`, `synth` or `ewi` for the models other than spectral. Hybrid branches
are addressed as `waveguide.<key>` and `spectral.<key>`, the parts of a
[synth sound](synth-engine.md) as `layer1.<key>` and `route1.<key>`. An EWI document carries its
patch bytes, which are not edited as parameters.

To play the sound, copy its file into the `sounds` folder of the configuration directory
([user guide](user-guide.md#sounds-and-versions)). To add it to the sounds that come with
DigiWinds, see [sounds/README.md](../sounds/README.md).

`dw-lab demo saints --out saints.wav` renders one of the [demo pieces](../demos/README.md); with
several `--sound`, one instrument after the other.

## Sweep

`dw-lab sweep spec.json --out job` renders every combination of the values you list, plus the
unchanged sound:

```json
{
  "version": 1,
  "base": "clarinet",
  "vary": { "soft_brightness": [0.6, 0.8, 1.0] },
  "train": [{ "take": "phrase.jsonl", "reference": "recording.wav" }],
  "heldOut": [{ "take": "other.jsonl", "reference": "other.wav" }]
}
```

References are optional WAV or AIFF recordings of the same notes. With them, `results.json` lists
the trials that nothing beats on every measure (harmonics, pitch, attack) over the training phrases,
with their held-out measures. The level span is reported but not ranked: it means nothing against a
normalised recording.

Listen before choosing: `dw-lab blind job 1 4` makes level-matched copies in a hidden order.
`dw-lab promote job 4 new.json --id user:new` saves the winner, `dw-lab reproduce job 4` renders a
trial again and compares, and `dw-lab cancel job` stops a running sweep.

## Load

```sh
dw-lab load waveguide:trumpet+hybrid:french-horn --paced --busy --effects --seconds 60
```

`load` plays the sounds without an audio device and reports the render time per audio period, missed
deadlines and how loud two parts add up. `--paced` keeps real time and `--busy` switches sounds and
records meanwhile. Without a sound it goes through all of them. `--frames` and `--rate` set the
period.

## Stability, registers, score, fit

```sh
dw-lab stability waveguide:trumpet
dw-lab registers waveguide:alto-sax
dw-lab score waveguide:trumpet trumpet --recordings recordings/ --try steepen=8 --try steepen=12
dw-lab fit waveguide:trumpet mine.json --id user:mine --recordings recordings/
dw-lab fit clarinet other.json --id user:other --recordings recordings/ --vary slope --vary formant1_db=-6..12
dw-lab diff waveguide:trumpet mine.json
```

* **`stability`** plays held notes, swells, slurs, repeated tonguing and several kinds of start over
  the range and reports what a player would notice: notes that speak late, sit on the wrong partial,
  warble, or are missed in a slur. It needs no recording.
* **`registers`** works out, without playing, how fast each note of a waveguide builds up and whether
  another register is faster: why a note speaks late, or needs help.
* **`score`** puts sounds, and variants of them (`--try`), side by side on one card: tone and noise
  against the recordings, level and brightness at each breath against a sound that responds well
  (`--like`), attacks, slurs and the faults of `stability`. Each line has the limit at which it is a
  fault. Without recordings the lines that need them are left out. `--settle` tunes each variant and
  works out its output path and level first.
* **`fit`** searches for the sound with the best card and saves it as a new sound if it is better. A
  waveguide needs no `--vary`: everything that decides how it speaks is searched. 400 candidates
  take one to three minutes on 16 threads. For other sounds name a few parameters: with many, a good
  match can hide an unlikely instrument. `--weigh tone=3` lets a line count for more.
* **`diff`** lists what changed.

`sweep`, `fit` and `score` pause while someone plays `dw-sound` on the same machine; `--no-wait`
goes on. Dynamics of recordings are read from the file names (`.pp.`, `mezzo-forte`). MP3 needs
`ffmpeg`.

The measures choose candidates; listen before you keep one. What they measure and how the fits work
is in [modeling-theory-and-fitting.md](modeling-theory-and-fitting.md); how to get reference
recordings is in [its first section](modeling-theory-and-fitting.md#1-reference-data).
