#!/usr/bin/env bash
# Second part of appliance/build.sh pi: makes the image in a container with rpi-image-gen's own Debian.
#   build.sh <work directory> <staged files> <digiwinds.txt> <debug: 0 or 1>
# On a computer that is not an ARM one the programs of the image run through emulation while it is made.
set -euo pipefail
work="$1" stage="$2" settings="$3" debug="$4"
here="$(cd "$(dirname "$0")" && pwd)"
command -v podman >/dev/null || { echo "install podman" >&2; exit 1; }

if [ ! -d "$work/rpi-image-gen" ]; then
  git clone -q --depth 1 --branch "$RPI_VERSION" https://github.com/raspberrypi/rpi-image-gen "$work/rpi-image-gen"
fi
[ "$(git -C "$work/rpi-image-gen" describe --tags)" = "$RPI_VERSION" ] || { echo "$work/rpi-image-gen is not $RPI_VERSION: remove it" >&2; exit 1; }

podman build -q -t digiwinds-pi-build -f "$here/Containerfile" "$work"
country="$(sed -n 's/^WIFI_COUNTRY=\([A-Z][A-Z]\).*/\1/p' "$settings")"
mkdir -p "$work/pi" "$work/out"
podman run --rm --privileged --security-opt label=disable \
  -v "$here:/source:ro" -v "$stage:/stage:ro" -v "$settings:/digiwinds.txt:ro" -v "$work/pi:/work" \
  digiwinds-pi-build bash -c '
    set -e
    if [ "$(uname -m)" != aarch64 ]; then
      # A register of this container alone: the computer it runs on is not changed.
      mount -t binfmt_misc binfmt_misc /proc/sys/fs/binfmt_misc
      cat /usr/lib/binfmt.d/qemu-aarch64*.conf >/proc/sys/fs/binfmt_misc/register
    fi
    /opt/rpi-image-gen/rpi-image-gen build -S /source -c digiwinds.yaml -B /work -- "$@"
  ' build IGconf_digiwinds_stage=/stage IGconf_digiwinds_settings=/digiwinds.txt \
    "IGconf_digiwinds_debug=$([ "$debug" = 1 ] && echo y || echo n)" "IGconf_ieee80211_regdom=${country:-00}"
# Named after the day it was made; the latest is the one of this run.
image="$(ls -t "$work"/pi/image-digiwinds-pi-*/digiwinds-pi.img | head -1)"
mv "$image" "$work/out/digiwinds-pi.img"
