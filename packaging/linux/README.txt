DigiWinds: dw-sound (Linux)

This archive needs no FUSE and no installation:

    ./dw-sound --help
    ./dw-sound                 (opens the console in a terminal; F4 = devices)

Web app: while dw-sound runs, open http://127.0.0.1:7878 in a browser on the same machine.
To let the page change things, open the link that `./dw-sound --web-link` prints.

It uses the system's ALSA library (libasound.so.2; Debian / Raspberry Pi OS: sudo apt install libasound2).
An EWI factory bank named EWI4000_FactoryBank.syx is found automatically in ~/.config/digiwinds
(or else in testdata/factory next to dw-sound). It is not included: bring your own.

./dw-lab works on sounds and takes without any audio device; run it without arguments for help.

Real-time priority: see packaging/README.md in the source tree. On Raspberry Pi OS Lite:
sudo apt install rtkit.
