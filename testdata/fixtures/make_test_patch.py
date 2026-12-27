#!/usr/bin/env python3
"""Writes dw_test_saw.syx, a self-made EWI4000s program for tests.

The frame layout and block addresses are protocol facts (Documentation/ewi4000s-patch-format.md).
Every sound parameter below was chosen for this file; none is taken from Akai's factory bank.
"""
import pathlib

patch = bytearray(206)

def put(offset, *values):
    patch[offset:offset + len(values)] = bytes(values)

put(0, 0xF0, 0x47, 0x64, 0x7F, 0x00, 0x00, 0x45, 0x34, 0x6B, 0x09, 0x26, 0x06)
put(12, *b"DigiWinds Test Saw".ljust(32))
# Oscillators: prefix, octave, semitone, fine, beat, -, saw, tri, square, pw, pwm f/d,
# sweep d/t, breath depth/attain/curve/threshold, level
put(44, 0x40, 0x12, 0x00, 64, 64, 64, 0, 0, 80, 0, 100, 64, 0, 0, 64, 0, 64, 6, 64, 0, 110)
put(65, 0x41, 0x12, 0x00, 64, 64, 66, 0, 0, 90, 0, 0, 64, 0, 0, 64, 0, 64, 6, 64, 0, 60)
# Filters: prefix, mode, cutoff, q, key follow, breath mod, lfo f/d/b/threshold, sweep d/t, curve
put(86, 0x48, 0x0C, 0x00, 0, 100, 24, 64, 80, 0, 0, 0, 0, 64, 0, 64)
put(101, 0x49, 0x0C, 0x00, 4, 124, 5, 64, 0, 0, 0, 0, 0, 64, 0, 64)
put(116, 0x4A, 0x0C, 0x00, 2, 90, 30, 64, 40, 0, 0, 0, 0, 64, 0, 64)
put(131, 0x4B, 0x0C, 0x00, 4, 124, 5, 64, 0, 0, 0, 0, 0, 64, 0, 64)
put(146, 0x4F, 0x03, 0x00, 0, 124, 64)          # anti-alias
put(152, 0x50, 0x03, 0x00, 10, 70, 2)           # noise time, breath, level
# Misc: bend range, step, bite vibrato, filter links, formant, xfade, key trigger, -, chorus switch
put(158, 0x51, 0x0A, 0x00, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0)
put(171, 0x58, 0x03, 0x00, 0, 100, 0)           # bite tremolo, amp, octave level
put(177, 0x70, 0x09, 0x00, 20, 0, 0, 30, 0, 0, 0, 20, 127)
put(189, 0x71, 0x05, 0x00, 40, 30, 60, 0, 127)  # delay
put(197, 0x72, 0x05, 0x00, 127, 40, 64, 60, 60) # reverb
put(205, 0xF7)

pathlib.Path(__file__).with_name("dw_test_saw.syx").write_bytes(patch)
