# A box that starts into DigiWinds

A Raspberry Pi 5 or 500, or a PC handheld such as the ROG Ally, that is switched on and plays: no
login, no desktop, no internet. It takes the controller and the speaker that are plugged in, finds
Bluetooth controllers, and makes a wireless network of its own for the controls on a phone.

| | Raspberry Pi 5 / 500 | PC or handheld |
|---|---|---|
| Starts from | SD card or USB stick | USB stick; what is on the computer is not touched |
| Made with | [rpi-image-gen](https://github.com/raspberrypi/rpi-image-gen), Debian 13 | [mkosi](https://github.com/systemd/mkosi), Fedora 45 |
| System | Read-only, in two copies (A and B) | Read-only, one copy |
| Kept between starts | Sounds, settings, takes, paired controllers | The same |
| Tested | See [below](#what-has-been-tested) | See [below](#what-has-been-tested) |

Both take the same files from [common/](common/): services, network, settings.

## Make an image

Needs Linux with `podman` and `git`, some 10 GB of space, and an internet connection. Nothing is
installed on the computer and no root rights are needed.

```sh
scripts/build-release.sh linux-x86_64 linux-aarch64   # dw-sound itself
appliance/build.sh pc                                 # target/appliance/out/digiwinds-pc.raw
appliance/build.sh pi                                 # target/appliance/out/digiwinds-pi.img
```

The first run makes `local/appliance/digiwinds.txt`, which git ignores, with a random password for the
network and the country from this computer's language settings. Look at it before you go on: the
country decides which radio channels may be used. The image contains this file, so **an image is for
your own use, not for publishing**.

It also makes `target/appliance/card.html`: a page to print, with one code that joins the network
and one that opens the controls.

## Write it to a card or stick

This erases the card or stick. Look twice at which device it is (`lsblk`).

* On any system: Raspberry Pi Imager ("Use custom") or balenaEtcher.
* On Linux, with the right name in place of `sdX`: `sudo dd if=target/appliance/out/digiwinds-pc.raw of=/dev/sdX bs=4M conv=fsync status=progress`

**Raspberry Pi**: put the card in and switch on.

**ROG Ally**: plug the stick in through a USB-C hub, hold *volume down* while switching on, and choose the
stick. If it refuses the stick, switch Secure Boot off in the same setup screens, since the image is not
signed. Bazzite stays as it is, and starts again when the stick is out. No image of Bazzite's own is
needed for any of this.

## Use it

* **Controller**: over USB, just plug it in. Over Bluetooth, switch its Bluetooth on: it is found, paired
  if it wants to be, and found again after every start ([more](#bluetooth-controllers)).
* **Speaker**: a USB speaker, headphone adapter or audio interface; on a handheld also what is built in, its
  speakers and its headphone jack. What is plugged into USB goes first; **Setup** in the web
  app chooses another. Bluetooth speakers are not used: they add far too much delay. Nor is HDMI on the
  Raspberry Pi, since its driver takes only a digital format that DigiWinds does not write.
* **Phone**: scan the first code to join, the second to open `http://10.77.0.1/`. The phone may say
  that the network has no internet; choose to stay connected. `http://digiwinds.local/` should
  work too.
* **Screen of a handheld or PC**: the web app, for touch, drawn as large as on a phone. `ZOOM` in the
  settings sets another size, and `SCREEN=text` starts with the text screen instead. With a keyboard,
  Ctrl+Alt+F1 shows the text screen, Ctrl+Alt+F2 the codes to scan, Ctrl+Alt+F3 the web app. On the text
  screen the buttons of a game controller choose sounds; while the web app is shown, its shoulder buttons step
  through the presets.
* **Screen and keyboard on the Raspberry Pi**: the player is on the first screen, the codes to scan on the
  second (Alt+F2).
* **Switching off**: pull the plug. The system is never written to.
* **A newer version**: write a new image. That also erases the sounds, takes and settings saved in the box, so
  save sounds from the web app to the phone or computer first.

## Bluetooth controllers

Nothing needs to be set up. The box looks for instruments and adapters that offer MIDI over Bluetooth and takes
the first; choose another under **Setup, Signal**.

* **Roland Aerophone** (measured with the AE-30): switch it on, and set **System, Bluetooth** to *On* in its menu. That is
  all: the box pairs with it the first time, without a code and without a question on the instrument. Do not
  use its *BT Audio Pairing*, which is for playing music from a phone. It keeps only one link at a time, so close Roland's
  app on the phone, and leave a WIDI adapter or a footswitch switched off meanwhile.
* **WIDI adapters** need no pairing.
* **If it does not connect**: switch the instrument's Bluetooth off and on. If it was paired with something else
  since, or its Bluetooth was reset, the box notices and pairs anew.

If the link is lost, the note that sounds is ended at once and the box connects again as soon as the instrument
is heard. The text screen and the log say why the link was lost, as far as the system knows.

Handhelds have small antennas next to their wireless one, and the Bluetooth of some, the ROG Ally among them, has a
history of trouble in Linux. The box keeps it from going to sleep, which is one cause. If links are still lost,
a small USB Bluetooth adapter on a short cable is the way out: the box prefers one that is plugged in over
what is built in. A cable from the instrument avoids the question.

## Settings

`digiwinds.txt` is in the small partition that Windows, macOS and Linux show when the card or stick is
plugged in (`BOOTCONFIG` on the Raspberry Pi, `DIGIWINDS` on the stick). It can be changed there;
[settings](common/usr/share/digiwinds/settings) lists what it may contain. Without a password or a
country the box makes no network.

## The network

The box is an access point (hostapd) and gives out addresses (systemd-networkd), but neither a way to the
internet nor a name server, so phones keep their mobile connection for the rest. It is the same on
the Raspberry Pi and on a PC whose wireless device can be an access point.

It uses 5 GHz where that is allowed: on 2.4 GHz it would share the air, and on the Raspberry Pi the
antenna too, with a Bluetooth controller. If a device refuses 5 GHz it falls back to 2.4 GHz.

Everyone who knows the password may change the sound; there is no second one. A
cable to another network makes the box a guest there: the controls can be reached, but only with
the link that has a key.

## Delay

What is done for it, in both images: real-time priority for sound, MIDI and Bluetooth, the processor at full
speed and kept out of deep sleep, interrupts of USB ahead of the rest, and 7.5 to 15 ms
between the messages of a Bluetooth controller. What remains is mostly in the speaker or adapter, and
is worth a comparison: a plain class-compliant adapter on wired headphones is the quickest there is.

**Buffer.** *Automatic* starts at 48 frames (1 ms) and takes the next size when the output cannot keep up. To find the
limit yourself, choose a size under **Setup, Signal** in the web app, or on the Devices screen (F4): it is then
kept, even if it stutters, and the count of dropouts beside it tells whether it does. The choice is
remembered; `BUFFER` in `digiwinds.txt` goes before it.

To measure how much of the time per buffer the sounds take on a Raspberry Pi, copy
`dist/dw-sound-*-linux-aarch64.tar.gz` to one that runs Raspberry Pi OS and run

```sh
./dw-lab load --paced --busy --effects
```

On a Raspberry Pi 500 (64 frames, a busy processor, effects on) all 120 sounds and pairs
kept every deadline. The dearest pair takes 16 % of the time, and 21 % in the slowest of a thousand periods; the
single slowest period of all took 30 %. So the standard kernel is quick enough. One made for real time is one line in
[pi/config/digiwinds.yaml](pi/config/digiwinds.yaml) away, but its makers call it experimental.

## What has been tested

On real hardware, by a player: both images start and play; a Bluetooth controller works through a WIDI
adapter; the load on a Raspberry Pi 500 was measured (above).

In a virtual machine:

| | Result |
|---|---|
| Starts | Plays 3.6 s after the kernel starts, also from a simulated USB stick |
| Screen of 1920 by 1080, drawn 2.25 times as large as on the ROG Ally | Sharp and complete; keys, lists and scrolling work by touch |
| Buffer | Automatic settles at 96 frames with the simulated speaker; a chosen size is kept, also after a restart |
| Instrument that wants to be paired, as the Aerophone | Paired and connected within 0.1 s; without a Bluetooth adapter, or with one that vanishes, the box goes on |
| Link lost during a note | The note ends at once; connected again after 0.24 s |
| Instrument that has forgotten the pairing | Paired anew after 5 s |
| Power cut | Settings, pairings and log are kept |
| Phone joins the network, opens and uses the controls | Yes, with a simulated wireless device at 5 GHz |

The Raspberry Pi image is checked in parts only, under emulation.

**Not verified on hardware:** an Aerophone paired directly by these images, the touch screen, speakers and
headphone jack of the ROG Ally, its wireless device as an access point, and the time from switching on to
the first note.

## Look inside

The box writes down what it does and what it found: sound cards with their controls, USB devices, Bluetooth. The log is
kept over a restart, up to 48 MB. To read it, plug the card or stick into a Linux computer and open its partition
`dw-state` (the stick) or `PERSISTENT` (the card):

```sh
sudo journalctl --directory=/run/media/$USER/dw-state/log/journal \
  -u digiwinds -u digiwinds-report -u bluetooth -u digiwinds-screen
```

`ble:` lines tell how well a Bluetooth link does, and why one was lost.

`--debug` when making an image adds a root shell without a password on the ninth screen (Alt+F9), for your own tests only.
