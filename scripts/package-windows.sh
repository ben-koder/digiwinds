#!/usr/bin/env bash
# Cross-builds dw-sound and dw-lab for Windows (x86_64, MinGW) from Linux, with ASIO, and zips it into dist/.
# Needs the toolchain from packaging/Containerfile (run it through scripts/build-release.sh).
# DW_ASIO=0 builds without ASIO (WASAPI only, no Steinberg SDK needed).
# For a native MSVC build on Windows use scripts/build-windows.ps1.
set -euo pipefail

target=x86_64-pc-windows-gnu
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
tdir="${CARGO_TARGET_DIR:-$root/target}"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)"

features=()
if [ "${DW_ASIO:-1}" != 0 ]; then
  CPAL_ASIO_DIR="$("$root/scripts/fetch-asio-sdk.sh")"
  export CPAL_ASIO_DIR
  # Newer SDK headers use the C++ library, which bindgen's clang does not find for MinGW by itself.
  # These are the compiler's own search directories, without GCC's private C headers.
  includes="$(x86_64-w64-mingw32-g++ -E -x c++ - -v </dev/null 2>&1 |
    sed -n '/search starts here/,/End of search list/s/^ //p' | grep -E 'c\+\+|mingw32/include$')"
  BINDGEN_EXTRA_CLANG_ARGS_x86_64_pc_windows_gnu="$(printf -- '-isystem%s ' $includes)"
  export BINDGEN_EXTRA_CLANG_ARGS_x86_64_pc_windows_gnu
  features=(--features asio)
fi
[ "${DW_WEB:-1}" = 0 ] || features+=(--features web)
cargo build --release --locked -p digiwinds-native --bin dw-sound --target "$target" "${features[@]}"
cargo build --release --locked -p digiwinds-lab --target "$target"

name="dw-sound-$version-windows-x86_64"
stage="$tdir/windows-package/$name"
rm -rf "$stage"
mkdir -p "$stage"
install -m755 "$tdir/$target/release/dw-sound.exe" "$stage/dw-sound.exe"
install -m755 "$tdir/$target/release/dw-lab.exe" "$stage/dw-lab.exe"
x86_64-w64-mingw32-strip "$stage/dw-sound.exe" "$stage/dw-lab.exe"
install -m644 packaging/windows/README.txt "$stage/README.txt"
install -m644 LICENSE "$stage/LICENSE.txt"
licensed=()
[ "${DW_ASIO:-1}" = 0 ] || licensed+=(digiwinds-native/asio)
[ "${DW_WEB:-1}" = 0 ] || licensed+=(digiwinds-native/web)
node scripts/third-party-licenses.mjs "$target" "${licensed[@]}" > "$stage/THIRD-PARTY-LICENSES.txt"
[ "${DW_WEB:-1}" = 0 ] || install -m644 apps/web/dist/web/3rdpartylicenses.txt "$stage/web-app-licenses.txt"
[ "${DW_ASIO:-1}" = 0 ] || install -m644 packaging/windows/ASIO-NOTICE.txt "$stage/ASIO-NOTICE.txt"

mkdir -p dist
rm -f "dist/$name.zip"
(cd "$tdir/windows-package" && zip -qr "$root/dist/$name.zip" "$name")
echo "built dist/$name.zip"
