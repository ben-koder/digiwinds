# Release builds

`scripts/build-release.sh [linux-x86_64] [linux-aarch64] [windows] [all]` builds in a Debian 12
container (`Containerfile`; podman or docker) and writes to `dist/`:

| Output | Notes |
|---|---|
| `dw-sound-<v>-linux-x86_64.AppImage`, `…-linux-aarch64.AppImage` | Uses the system's `libasound.so.2` and `libpipewire-0.3.so.0`; needs glibc 2.36+ and FUSE (below) |
| `dw-sound-<v>-linux-x86_64.tar.gz`, `…-linux-aarch64.tar.gz` | The same program without FUSE: unpack and run `./dw-sound` |
| `dw-sound-<v>-windows-x86_64.zip` | MinGW cross build, WASAPI and ASIO, no runtime DLLs |

`scripts/build-windows.ps1` is the native MSVC alternative on a Windows machine.

`dw-sound` carries the web app and serves it on its control port. The container builds it with Node
first; `DW_WEB=0` leaves it out. Outside the container: `scripts/build-web.sh`, then
`cargo build --release -p digiwinds-native --features web`.

## AppImage does not start (Linux, Raspberry Pi)

An AppImage is mounted through FUSE when it starts. Without a working FUSE the runtime prints
`Cannot mount AppImage, please check your FUSE setup.` and then `open dir error: No such file or
directory` (about its temporary `/tmp/.mount_dw-sou…` directory). The runtime needs `fusermount` or
`fusermount3` on the `PATH` and access to `/dev/fuse`. Any of these fixes it:

- `sudo apt install fuse3` (Debian, Raspberry Pi OS, Ubuntu) / `sudo dnf install fuse` (Fedora);
- `./dw-sound-….AppImage --appimage-extract-and-run`: unpacks to a temporary directory instead of mounting;
- use the `.tar.gz` of the same architecture: no FUSE, no AppImage runtime.

If it starts but then reports `…/dw-sound: … libasound.so.2 … No such file or directory`, the ALSA library
is missing (`sudo apt install libasound2`, or `libasound2t64` on newer releases); `AppRun` says so too.
The same goes for `libpipewire-0.3.so.0` (`sudo apt install libpipewire-0.3-0`; `pipewire-libs` on Fedora).
The aarch64 build needs a 64-bit OS; on a 32-bit Raspberry Pi OS the same "No such file" appears
because the loader for 64-bit programs is missing (`dpkg --print-architecture` must say `arm64`).

## Real-time priority (Linux)

On Linux the threads that make the sound, read MIDI and read Bluetooth ask for real-time scheduling
when they start: `SCHED_FIFO` directly if the user's `rtprio` limit allows it (priority 70, 75 and 65),
else through rtkit over D-Bus, which gives them 10. The Devices screen's log (and plain mode) says which
one worked: `audio: real-time priority (rtkit)`.

- Fedora, Ubuntu and other desktops with PipeWire/PulseAudio already run rtkit: nothing to do.
- Raspberry Pi OS Lite / headless boxes: install `rtkit` (`sudo apt install rtkit`), or, better, put the
  user in the `audio` group and allow it in `/etc/security/limits.d/audio.conf`:
  `@audio - rtprio 95` and `@audio - memlock unlimited`, then log in again. In a systemd unit these are
  `LimitRTPRIO=95` and `LimitMEMLOCK=infinity`. With the latter the program also keeps itself in memory.

Without either the program still runs, at normal priority, and logs `no real-time priority (…)`. A sound
that takes more computing time than there is drops out, and the threads go on at normal priority for 5 s;
the program is not ended, as the system would by default.

If the user may write to `/dev/cpu_dma_latency`, the program also keeps the processor from sleeping so
deeply that it wakes too late for a short buffer (this costs battery, so desktops do not allow it).

## Sound straight to the hardware (Linux)

`--host ALSA --device "hw:CARD=<name>,DEV=0"` leaves out the desktop's sound server. `--help` lists the
devices with these addresses, which stay the same whatever order the cards are found in. Some USB speakers need `--buffer 96` this way (2 ms) and drop out with 64.

## A box that runs by itself

`dw-sound --appliance` starts without an audio output or MIDI input and takes what is plugged in: the
output chosen before if it is there, else a USB speaker or headphone adapter, a USB audio interface, a
built-in output, a screen, in this order. If the device cannot do with the buffer that is set, it takes the
next larger one that works, up to 256 frames. System images made around this are in
[appliance/](../appliance/README.md).

## ASIO (Windows)

ASIO needs the Steinberg ASIO SDK at build time. `scripts/fetch-asio-sdk.sh` downloads it into the
cargo home (never into the repository) and the scripts set `CPAL_ASIO_DIR`. The SDK is available
under the Steinberg ASIO licence or GPLv3: **a build that includes it and is given to others has to
follow one of them** (the zip carries `ASIO-NOTICE.txt`). DigiWinds itself is
GPL-3.0-or-later, so give such a build out under the GPL, with its source. For a WASAPI-only build: `DW_ASIO=0
scripts/build-release.sh windows`, or `build-windows.ps1 -NoAsio`.

`third_party/asio-sys` is the crates.io `asio-sys` 0.4.0 with three changes in its `build.rs`
([PATCHED.md](../third_party/asio-sys/PATCHED.md)): the library is recompiled on every MinGW run, the SDK
root is on the include path, and bindgen's layout assertions are off, because they fail for MinGW (its C++
ABI reuses the base class's tail padding; Rust only calls the `extern "C"` helpers, never that struct).
`[patch.crates-io]` in the workspace `Cargo.toml` uses it.
The Windows ASIO build is verified to compile and link; it is not run against an ASIO driver
automatically, so test it with your interface.

ASIO drivers are handled with care in `engine.rs` (`asio_host`): the SDK has one global driver and
initialises COM on the first thread that uses it, and cpal's device iterator loads every driver (a
running one is initialised a second time, then exited when the temporary device is dropped, which
crashed ASIO4ALL). So driver names are read without loading, the chosen driver is loaded once by name on
the engine thread, the driver's reset requests are honoured, and the watchdog never restarts a
driver that is merely slow to start.

Native MSVC builds need LLVM (`winget install LLVM.LLVM`) for bindgen.
