DigiWinds: dw-sound (Windows 11, 64-bit)

Run dw-sound.exe from Windows Terminal or PowerShell. It plays through WASAPI or ASIO, and takes
MIDI from a USB MIDI port (the EWI) or BLE-MIDI. Press F4 for the Devices screen: audio API, output
device, buffer size, sample rate, MIDI input and MIDI timing; Enter applies them and restarts the
engine without leaving the program. The choice is saved and used the next time. The mouse works too.

    .\dw-sound.exe --help                       lists audio APIs, outputs and MIDI inputs
    .\dw-sound.exe --host ASIO --device "Example USB ASIO" --buffer 64
    .\dw-sound.exe --host WASAPI --buffer 128

Settings are kept in %APPDATA%\digiwinds, recorded takes in %LOCALAPPDATA%\digiwinds\takes.

Web app: while dw-sound runs, open http://127.0.0.1:7878 in a browser on the same machine.
To let the page change things, open the link that `dw-sound --web-link` prints.

Low latency
- ASIO is the way to low latency: install your interface's ASIO driver (or FlexASIO / ASIO4ALL for
  other devices) and choose it on the Devices screen. ASIO has no default device, so one must be
  chosen. The interface takes the sample rate set in its control panel; dw-sound asks for 48000 Hz.
  Buffers of 64-128 frames are typical; the driver rounds to what it supports.
- WASAPI shared mode works in ~10 ms periods whatever buffer is requested.
- Close other programs that use the ASIO driver: most drivers allow only one.
- Set the output device's sample rate to 48000 Hz in WASAPI mode, turn off "Audio enhancements",
  use Windows' Best performance power mode, and prefer wired audio (Bluetooth adds 100 ms or more).

ASIO4ALL
- Open its panel (tray icon) and switch on the output device you want before starting dw-sound.
- Do not change its buffer size or sample rate while dw-sound runs: ASIO4ALL then asks the program to
  reset the driver, and dw-sound restarts the engine once (the log says "driver asked for a reset").
  Set them first, or let dw-sound ask for the buffer (F4) and leave the rate on "automatic", which
  uses the driver's current rate.
- dw-sound loads only the driver you chose, and only once; opening the Devices screen or refreshing the
  list does not touch the running driver.

Timing
MIDI events keep the time at which they were played (BLE-MIDI: the device's own time stamps) and
are placed on the exact sample, later by one delay that is the same for every note. The program
finds that delay itself: the smallest one that still places every event (about one audio period for
USB MIDI, more for BLE), raising it at once if the link turns out slower and lowering it slowly if
it improves. So fast passages keep their rhythm whatever the buffer size. The Devices screen shows
the delay in use, and can fix it instead (--midi-delay <ms>).

Without --bank, EWI4000_FactoryBank.syx in %APPDATA%\digiwinds is used, or else the one in
testdata\factory next to dw-sound.exe (no bank is included: bring your own).

dw-lab.exe works on sounds and takes without any audio device; run it without arguments for help.
