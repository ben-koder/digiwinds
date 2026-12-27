#!/usr/bin/env python3
"""Writes a synthetic EWI-like phrase as a version 1 take, phrase.jsonl.

It covers quiet breath before a key, tonguing, repeated notes, overlapping fingering, a fast
slur, a leap, bend, glide, a long decay and a reset. No recording is involved."""
import json
import pathlib

events = []
def ev(ms, status, d1, d2):
    events.append((int(round(ms * 1000)), status, d1, d2))
def breath(ms, v):
    ev(ms, 0xB0, 2, max(0, min(127, v)))
def ramp(ms, a, b, dur, step=5.85):
    n = max(1, int(dur / step))
    for i in range(n + 1):
        breath(ms + i * step, round(a + (b - a) * i / n))
def on(ms, note):
    ev(ms, 0x90, note, 100)
def off(ms, note):
    ev(ms, 0x80, note, 0)

# Quiet breath, then a tongued attack: the pressure step precedes the key by 9 ms.
ramp(20, 3, 9, 60)
breath(100, 72); breath(107.3, 96); on(109.1, 62); ramp(115, 96, 88, 200)
ramp(320, 80, 0, 14); off(337.4, 62)
# Repeated tongued notes.
for i, start in enumerate((420.0, 520.7, 621.3)):
    breath(start, 60 + 10 * i); breath(start + 6.1, 84 + 10 * i); on(start + 9.2, 62)
    ramp(start + 60, 84 + 10 * i, 0, 16); off(start + 79.9, 62)
# Legato with overlapping keys, a fast slur run and a leap.
breath(760, 70); breath(766, 90); on(769, 60)
for i, note in enumerate((62, 64, 65, 67, 69)):
    t = 900 + i * 47.3
    on(t, note); off(t + 1.0, (60, 62, 64, 65, 67)[i])
    breath(t + 3.1, 92 + i)
on(1180, 81); off(1181.2, 69)
on(1300, 72); off(1340, 72)          # a key pressed and released over a held one: fall back
# A breath dip around a note change, keys overlapping.
breath(1420, 0); on(1421, 83); off(1422, 81); breath(1426, 90)
# Bite vibrato and a downward bend.
for k in range(40):
    v = 8192 + int(1500 * [0, 1, 0, -1][k % 4])
    ev(1500 + k * 11.0, 0xE0, v & 0x7F, v >> 7)
for k in range(12):
    v = 8192 - k * 600
    ev(1960 + k * 8.0, 0xE0, v & 0x7F, v >> 7)
ev(2070, 0xE0, 0, 64)
# Glide plate, then release it.
ev(2100, 0xB0, 5, 70); on(2150, 76); off(2151, 83); on(2350, 64); off(2351, 76); ev(2500, 0xB0, 5, 0)
# Breath attack: note-on at the threshold of a slow rise, then a long decay.
ramp(2560, 90, 0, 20); off(2582, 64)
ramp(2700, 0, 100, 240); on(2735, 67); ramp(2950, 100, 0, 500); off(3452, 67)
# Silent reset, then one more note.
ev(3900, 0xB0, 120, 0)
breath(3960, 75); breath(3966, 101); on(3969, 69); ramp(4100, 101, 0, 20); off(4125, 69)

events.sort(key=lambda e: e[0])
header = {"format": "digiwinds-take", "version": 1, "sampleRate": 0, "precisionUs": 1, "source": "script", "exactStart": True}
records = [header] + [{"r": "raw", "t": t, "m": [s, a, b]} for t, s, a, b in events]
take = "".join(json.dumps(r, separators=(",", ":")) + "\n" for r in records)
pathlib.Path(__file__).with_name("phrase.jsonl").write_text(take)
