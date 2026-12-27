#!/usr/bin/env bash
# Makes the image of a box that starts straight into DigiWinds.
#   appliance/build.sh pc [--debug]    a USB stick for a PC or handheld (x86-64, UEFI)
#   appliance/build.sh pi [--debug]    a card for a Raspberry Pi 5 or 500
# Output goes to target/appliance/. Nothing is written to a card or stick: see appliance/README.md.
# --debug gives a root shell on Alt+F9, without a password.
#
# The network's name and password come from local/appliance/digiwinds.txt, which is made at the first
# run with a password of its own. The image contains them: it is for your own use, not for publishing.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
umask 022

mkosi_version=v27.1
rpi_version=v2.10.0

kind="${1:-}"
shift || true
debug=0
for argument in "$@"; do
  case "$argument" in
    --debug) debug=1 ;;
    *) echo "unknown option: $argument" >&2; exit 2 ;;
  esac
done
case "$kind" in
  pc) machine=x86_64 ;;
  pi) machine=aarch64 ;;
  *) sed -n '2,9s/^# \{0,1\}//p' "$0" >&2; exit 2 ;;
esac

version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
package="dist/dw-sound-$version-linux-$machine.tar.gz"
[ -f "$package" ] || { echo "$package is missing: run scripts/build-release.sh linux-$machine" >&2; exit 1; }

work="$root/target/appliance"
stage="$work/stage-$kind"
settings="$root/local/appliance/digiwinds.txt"

if [ ! -f "$settings" ]; then
  mkdir -p "$(dirname "$settings")"
  # The country of this computer's own settings, asked in the order in which they say where it stands.
  country="${DW_COUNTRY:-}"
  for name in "${LC_ALL:-}" "${LC_NUMERIC:-}" "${LC_TIME:-}" "${LANG:-}"; do
    [ -z "$country" ] || break
    country="$(sed -n 's/^[a-z]*_\([A-Z][A-Z]\).*/\1/p' <<<"$name")"
  done
  # Letters and digits that are not mistaken for one another when read from paper.
  password="$(LC_ALL=C tr -dc 'abcdefghjkmnpqrstuvwxyz23456789' </dev/urandom | head -c 12 || true)"
  (umask 077; printf '%s\n' "# See appliance/common/usr/share/digiwinds/settings for what can be set." \
    "WIFI_NAME=DigiWinds" "WIFI_PASSWORD=$password" "WIFI_COUNTRY=$country" >"$settings")
  echo "made $settings, country ${country:-not known: please fill in WIFI_COUNTRY}"
fi

rm -rf "$stage"
mkdir -p "$stage/usr/bin"
cp -r appliance/common/. "$stage/"
tar -xzf "$package" -C "$stage/usr/bin" --strip-components=1 "dw-sound-$version-linux-$machine/dw-sound"
chmod 755 "$stage/usr/bin/dw-sound"

# A page to print, with the codes for joining the network and opening the web app.
if [ "$(uname -m)" = "$machine" ]; then
  player="$stage/usr/bin/dw-sound"
else
  player="$work/dw-sound-$(uname -m)"
  own="dist/dw-sound-$version-linux-$(uname -m).tar.gz"
  [ -f "$own" ] && tar -xzOf "$own" "dw-sound-$version-linux-$(uname -m)/dw-sound" >"$player" && chmod 755 "$player"
fi
if [ -x "$player" ]; then
  (umask 077; "$player" --card "$settings" >"$work/card.html")
fi

fetch() { # name, address, version
  [ -d "$work/$1" ] || git clone -q --depth 1 --branch "$3" "$2" "$work/$1"
  [ "$(git -C "$work/$1" describe --tags)" = "$3" ] || { echo "$work/$1 is not $3: remove it" >&2; exit 1; }
}

case "$kind" in
  pc)
    fetch mkosi https://github.com/systemd/mkosi "$mkosi_version"
    mkdir -p "$stage/efi" "$work/cache" "$work/packages" "$work/out"
    cp "$settings" "$stage/efi/digiwinds.txt"
    options=()
    [ $debug = 0 ] || options+=(--kernel-command-line="console=ttyS0 console=tty0 systemd.debug_shell")
    # In a copy, since it keeps its tools next to its configuration.
    mkdir -p "$work/pc" && cp -r appliance/pc/. "$work/pc/"
    "$work/mkosi/bin/mkosi" -C "$work/pc" --force \
      --extra-tree="$stage" --output-directory="$work/out" --cache-directory="$work/cache" \
      --package-cache-dir="$work/packages" "${options[@]}" build
    image="$work/out/digiwinds-pc.raw"
    ;;
  pi) RPI_VERSION="$rpi_version" appliance/pi/build.sh "$work" "$stage" "$settings" "$debug"; image="$work/out/digiwinds-pi.img" ;;
esac
echo
ls -lh "$image"
[ ! -f "$work/card.html" ] || echo "to print: $work/card.html"
