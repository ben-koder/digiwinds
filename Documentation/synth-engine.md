# The synth engine

An electronic instrument for wind players: up to four layers of oscillator, filter and level,
shaped by how the player blows, tongues, slurs and bends. It is made for melodies, not for special
effects. Sounds are JSON documents like those of the other engines (`"type": "synth"`, ids
`synth:…`); 35 come with DigiWinds, in [sounds/standard/synth](../sounds/standard/synth/).

It stands beside the `ewi` engine, which emulates the Akai EWI4000s and keeps its sounds in that
instrument's [206-byte patches](ewi4000s-patch-format.md). Its eight sounds have namesakes here, so that
both can be played side by side. The code is in
[instrument/synth](../crates/digiwinds-core/src/instrument/synth/).

## 1. Ideas behind it

* **The breath is the envelope.** Level is breath to the power `loudness_exp`, with a rise and a release
  time and nothing else in between. The two envelopes there are shape other things.
* **What the player does is a source, not only what the controller sends.** A keyboard synth offers
  key, velocity and wheels. Here also: how hard the note was tongued, a push within a held note, a slur
  and how wide it was, and how deep the player's own vibrato is.
* **Loud is bright.** The oscillators and filters are chosen so that breath can add overtones smoothly.
* **It must stay clean when pushed.** Leads are played high and bright, where digital oscillators and
  distortion fold overtones back as noise that is out of tune.

## 2. Signal path

```text
layer 1..4:  oscillator ×1..7 → filter → highpass → level, pan ─┐
                                                                ├→ body → drive → level → chorus → delay → hall
routes: player, envelopes, LFOs → any of these                  ┘
```

Everything up to the level runs at twice the sample rate (at the rate itself above 80 kHz).

**Oscillators** (`kind`)

| Kind | What it is | Good for |
|---|---|---|
| `wave` | Mix of `saw`, `pulse` (with `width`), `triangle`, `sine`; hard sync by `sync_semitones` | Leads, reeds |
| `fm` | A sine modulated by another (`fm_ratio`, `fm_index`, `fm_feedback`) | Bells, glass, electric tones |
| `glow` | Modified FM: overtones only ever grow with `fm_index`, without the sudden gaps of FM | Brass, horns, soft voices |
| `noise` | White noise | Breath, chiff |
| `off` | | |

`voices` makes up to seven copies, `detune_cents` apart at the outside and `spread` over the stereo
image. `blend` is how loud the copies are against the one in the middle. At 1 they are equal, and two equal
copies cancel each other's fundamental now and then (by 20 dB and more); about 0.4 keeps a melody steady. Jumps and corners of the waves, also those of sync, are corrected by a band-limited step and ramp.

**Filters**

| Filter | What it is |
|---|---|
| `ladder24`, `ladder12` | Transistor ladder without a delay in its feedback; saturates at the input and in all four stages. Sings by itself from a `resonance` of about 0.95. 12 dB down at the cutoff |
| `lowpass`, `bandpass`, `highpass` | Clean, 12 dB per octave |

`cutoff_hz` is meant at middle C; `key_track` 1 lets it follow the key fully.

**Together:** three resonances (`body1_…`) that `body_morph` moves from `hz` to `to_hz`: a vowel, a hand
in a bell. Then a soft saturation with antiderivative antialiasing; `drive_bias` makes it lopsided, which
adds even harmonics. Chorus, delay and an eight-line hall belong to the sound and are replaced when the
player picks an effect setting of their own.

## 3. Playing

| Setting | Meaning |
|---|---|
| `attack_ms`, `release_ms` | How fast the level follows rising and falling breath |
| `glide_ms`, `leap_glide_ms` | Time of a slur, and more of it per octave |
| `slur_dip`, `leap_dip`, `slur_ms` | The small gap between two fingerings |
| `scoop_cents`, `scoop_ms` | A tongued note starts this far off and slides in |
| `drift_cents`, `drift_db` | Slow wavering of each layer by itself |
| `env1_tongue`, `env1_slur` | How much the envelope's height depends on the tonguing, and how high a slur lifts it again |

## 4. Modulation

Up to 24 routes. Each adds `amount` × source to its target:

```json
{ "from": "breath", "to": "layer1.cutoff", "amount": 3.0, "curve": 1.5, "threshold": 0.2, "via": "tongue" }
```

The source first counts only beyond `threshold`, is then bent by the exponent `curve`, and is multiplied
by `via`, another source. These three may be left out.

| Source | What it follows |
|---|---|
| `breath` | Breath, 0..1 |
| `push` | A rise of the breath within a held note |
| `tongue` | How hard the note was tongued |
| `slur`, `leap` | 1 at a slur and then falling; the same times its size in octaves, down is negative |
| `bend`, `vibrato`, `vibrato_depth` | The bend itself, its quick part in semitones, and how deep that is |
| `modulation`, `pressure` | CC 1 (such as the thumb pad of an Aerophone) and aftertouch |
| `key` | Octaves from middle C |
| `env1`, `env2`, `lfo1`, `lfo2`, `random` | Envelopes, LFOs, and one random value per tongued note |

| Target | Unit of `amount` |
|---|---|
| `level`, `drive` | dB |
| `pitch` | semitones |
| `morph`, `bias`, `chorus`, `delay`, `hall` | added to the setting |
| `lfo1.rate`, `lfo2.rate` | octaves |
| `layer1.…` to `layer4.…`, or `layers.…` for all | |
| … `cutoff` | octaves |
| … `pitch`, `sync` | semitones |
| … `drive` | dB |
| … `level`, `resonance`, `highpass`, `saw`, `pulse`, `triangle`, `sine`, `width`, `detune`, `index`, `pan` | added to the setting |

An example of what this gives: in `dw-ember-brass` the breath closes the "lips" (`layer1.index`,
`curve` 3), a push within a note and the player's own vibrato add bite, a hard tongue adds a puff of
noise, and only the upper half of the breath drives the sound into saturation.

## 5. The document

```json
{
  "format": "digiwinds-sound", "version": 1,
  "id": "synth:dw-example", "name": "Example", "refNote": 60,
  "model": { "type": "synth", "version": 1 },
  "parameters": { "attack_ms": 8.0, "lfo1_shape": "sine", "hall_mix": 0.2 },
  "layers": [ { "kind": "wave", "saw": 1.0, "filter": "ladder24", "cutoff_hz": 800.0 } ],
  "modulation": [ { "from": "breath", "to": "layers.cutoff", "amount": 4.0 } ]
}
```

This one is shortened: a real document holds every parameter, so that a later change of a default does not
change an old sound. Choices are written as names. `dw-lab params --model synth` lists all keys with range,
unit and choices. From the command line and in the designer, layers and routes are addressed as
`layer1.cutoff_hz` and `route1.amount`:

```sh
dw-lab fork synth:dw-lyric-reed mine.json --id user:mine --set layer1.filter=ladder12 --set layer1.cutoff_hz=600
```

## 6. The sounds

Each is built around something the player can do with it. "Pad" is CC 1, such as the thumb pad of an Aerophone.

| Kind | Sounds |
|---|---|
| Leads | `dw-analog-lead`, `dw-lyric-reed`, `dw-sync-cry`; `dw-silk-square` glides, hollow, its width breathing; `dw-moon-whistle` slides like a singing saw; `dw-feedback-wire` tips into feedback when a loud note is pushed; `dw-talking-wah` says *wah* on a hard tongue and turns the vowel with the bend; `dw-pixel-hero` flicks the octave on a hard tongue |
| Stacks | `dw-open-fifth`: more breath adds the fifth, then the octave below; `dw-quartal-sky`: every note a chord of fourths that the breath fans out |
| Brass | `dw-ember-brass`, `dw-velvet-horn`, `dw-cinema-brass`; `dw-horn-section` shakes when pushed |
| Reeds, organ | `dw-hollow-wood`; `dw-chrome-sax` growls when pushed; `dw-blues-harp`: vibrato is the hand around it; `dw-musette`: breath is the bellows; `dw-hurdy-drone`: the pad lets in drones on C and G; `dw-rotor-organ`: the pad speeds up the rotor |
| Air | `dw-bamboo-air`; `dw-clay-ocarina`; `dw-tape-flute`, which the pad wears out; `dw-wind-harp`, nothing but tuned wind |
| Strings, voices | `dw-amber-bow`; `dw-paper-strings`; `dw-vox-seraph`; `dw-night-choir` splits into octaves; `dw-overtone-singer`: breath whistles through the overtones of a deep note |
| Struck, pad | `dw-crystal-fm`; `dw-rosewood` and `dw-silver-pluck` strike every new note, and breath keeps it sounding; `dw-aurora` lingers after the note |
| Bass | `dw-round-bass`; `dw-rubber-bass`: tongue for the accent, slur for the slide |

## 7. What has been checked

By tests: tuning of every oscillator, folding of overtones, height and place of the filters' resonance,
finite output at the ends of every parameter's range, the same audio for every way of slicing time, no
memory use while playing, and that breath, tonguing, slurs and vibrato reach the sound. By measurement:

* Steady notes play within about 10 cents, most within 5, and the sounds are equally loud at firm breath
  within about 1 dB. The octaves and fifths that some add are meant.
* A sound takes 1 to 2.8 % of one core of a desktop, the dearest pair of parts 3.9 %. Nearly all of it
  goes into the ladders. All layers' ladders run side by side, four at a time (NEON on ARM, SSE2 on x86),
  and each tanh is written as a fraction, which gives a stage and its saturation the same denominator. The
  search takes three rounds; two would save more but were up to 30 dB further from the converged answer for
  bright, resonant sounds. The NEON code passes the tests on an emulated Cortex-A76.
* One phrase with a swell, a soft and a hard tongue, a push, slurs and leaps, vibrato and the thumb pad was
  played on 25 of the sounds, and its spectrogram looked at: what section 6 says of them does happen.
* The [card](modeling-theory-and-fitting.md#5-the-waveguide-engine-fitting-recipe) is made for acoustic
  instruments. On synths it reports an octave layer as a wrong note and detuned copies as warbling.

How they *sound and feel* is for players to judge.

## 8. Limits

* Two layers do not modulate each other (ring modulation, cross-modulation).
* No sampled waves. They would bring licences and large files, and answer the breath less well.
* EWI patches are not converted to synth sounds: few settings mean the same in both engines.
