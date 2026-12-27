#!/usr/bin/env bash
# Downloads the Steinberg ASIO SDK (needed to build dw-sound with ASIO support) into a cache and
# prints the directory to use as CPAL_ASIO_DIR. The SDK is never stored in this repository.
#
# Licence: Steinberg offers the SDK under the proprietary ASIO licence or under GPLv3. A program
# built with it and given to others must follow one of them (see packaging/README.md).
set -euo pipefail

url="${ASIO_SDK_URL:-https://www.steinberg.net/asiosdk}"
cache="${ASIO_SDK_CACHE:-${CARGO_HOME:-$HOME/.cargo}/asio-sdk}"

find_root() { { find "$cache" -type f -path '*/common/asio.h' 2>/dev/null || true; } | head -n1 | sed 's|/common/asio.h$||'; }

root="$(find_root)"
if [ -z "$root" ]; then
  mkdir -p "$cache"
  echo "downloading the ASIO SDK from $url" >&2
  curl -fsSL -o "$cache/sdk.zip" "$url"
  unzip -q -o "$cache/sdk.zip" -d "$cache"
  rm -f "$cache/sdk.zip"
  root="$(find_root)"
fi
[ -n "$root" ] || { echo "ASIO SDK not found after download" >&2; exit 1; }
echo "$root"
