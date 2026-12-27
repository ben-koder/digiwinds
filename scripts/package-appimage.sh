#!/usr/bin/env bash
# Builds dw-sound (and dw-lab, in the archive) for Linux and packs it as an AppImage in dist/.
#   scripts/package-appimage.sh <x86_64|aarch64>
# Needs the toolchain from packaging/Containerfile (run it through scripts/build-release.sh).
set -euo pipefail

arch="${1:?usage: package-appimage.sh <x86_64|aarch64>}"
case "$arch" in
  x86_64)  target=x86_64-unknown-linux-gnu;  strip=strip ;;
  aarch64) target=aarch64-unknown-linux-gnu; strip=aarch64-linux-gnu-strip ;;
  *) echo "unknown architecture: $arch" >&2; exit 2 ;;
esac

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
tdir="${CARGO_TARGET_DIR:-$root/target}"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)"
runtime="${APPIMAGE_RUNTIME_DIR:-/opt/appimage-runtime}/runtime-$arch"

web=()
[ "${DW_WEB:-1}" = 0 ] || web=(--features web)
cargo build --release --locked -p digiwinds-native --bin dw-sound --target "$target" "${web[@]}"
cargo build --release --locked -p digiwinds-lab --target "$target"

notices="$tdir/appimage/$arch/THIRD-PARTY-LICENSES.txt"
mkdir -p "$(dirname "$notices")"
# The names of the digiwinds-native features in this build.
node scripts/third-party-licenses.mjs "$target" ${web:+digiwinds-native/web} > "$notices"

appdir="$tdir/appimage/$arch/AppDir"
rm -rf "$appdir"
mkdir -p "$appdir/usr/bin" \
         "$appdir/usr/share/applications" "$appdir/usr/share/icons/hicolor/scalable/apps"
install -m755 "$tdir/$target/release/dw-sound" "$appdir/usr/bin/dw-sound"
"$strip" "$appdir/usr/bin/dw-sound"
install -m755 packaging/appimage/AppRun "$appdir/AppRun"
install -Dm644 LICENSE "$appdir/usr/share/licenses/digiwinds/LICENSE"
[ "${DW_WEB:-1}" = 0 ] ||
  install -m644 apps/web/dist/web/3rdpartylicenses.txt "$appdir/usr/share/licenses/digiwinds/web-app-licenses.txt"
install -m644 "$notices" "$appdir/usr/share/licenses/digiwinds/THIRD-PARTY-LICENSES.txt"
install -m644 packaging/appimage/dw-sound.desktop "$appdir/dw-sound.desktop"
install -m644 packaging/appimage/dw-sound.desktop "$appdir/usr/share/applications/dw-sound.desktop"
install -m644 packaging/appimage/dw-sound.svg "$appdir/dw-sound.svg"
install -m644 packaging/appimage/dw-sound.svg "$appdir/usr/share/icons/hicolor/scalable/apps/dw-sound.svg"
ln -sf dw-sound.svg "$appdir/.DirIcon"

mkdir -p dist
out="dist/dw-sound-$version-linux-$arch.AppImage"
rm -f "$out"
runtime_args=()
[ -f "$runtime" ] && runtime_args=(--runtime-file "$runtime")
ARCH="$arch" appimagetool "${runtime_args[@]}" "$appdir" "$out"
echo "built $out"

# The same files without FUSE (and without the AppImage runtime), for machines where mounting the
# image fails (no fusermount, containers, locked-down systems).
name="dw-sound-$version-linux-$arch"
stage="$tdir/linux-package/$arch/$name"
rm -rf "$stage"
mkdir -p "$stage"
install -m755 "$appdir/usr/bin/dw-sound" "$stage/dw-sound"
install -m755 "$tdir/$target/release/dw-lab" "$stage/dw-lab"
"$strip" "$stage/dw-lab"
install -m644 packaging/linux/README.txt "$stage/README.txt"
install -m644 LICENSE "$stage/LICENSE"
install -m644 "$notices" "$stage/THIRD-PARTY-LICENSES.txt"
[ "${DW_WEB:-1}" = 0 ] || install -m644 apps/web/dist/web/3rdpartylicenses.txt "$stage/web-app-licenses.txt"
tar -C "$stage/.." -czf "dist/$name.tar.gz" "$name"
echo "built dist/$name.tar.gz"
