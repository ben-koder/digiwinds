# The sounds that come with DigiWinds

Every sound is a JSON document. `dw-sound`, the web app and `dw-lab` read them from
here when they are built; no instrument is written in the program.

* `standard/<engine>/<name>.json`: the standard set, listed in the order of
  `standard.txt`.
* `alternatives/<engine>/<name>.json`: other versions of those instruments. `family`
  names the instrument, and the apps show a version under it. Any file put here is
  included in the next build.

An alternative is as loud as its standard sound (within 1.5 dB), so that the louder
one does not win for being louder. The trumpet, bassoon and soprano saxophone would
reach the limiter if they were louder still. The `classic` ones are not matched.

To add one, from any sound or document:

```sh
dw-lab fork best.json sounds/alternatives/waveguide/oboe-new.json \
  --id waveguide:oboe-new --name "Oboe (new)" --origin "What is different about it"
```

To make an alternative the standard sound, give its document the id, name and file
name of the standard one and drop its `family`.

The eight sounds in `standard/ewi`, the emulation of the EWI4000s, have namesakes in `standard/synth`, the
synth engine, so that they can be compared. What a synth document holds:
[synth-engine.md](../Documentation/synth-engine.md).

What the numbers in the waveguides mean, and how the fits were made:
[modeling-theory-and-fitting.md](../Documentation/modeling-theory-and-fitting.md).
