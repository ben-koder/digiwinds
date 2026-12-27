#!/usr/bin/env bash
# Release builds of dw-sound, run in a container so they work from any Linux host (Fedora included).
#   scripts/build-release.sh [linux-x86_64] [linux-aarch64] [windows] [all]    (default: all)
# Output goes to dist/: AppImages for Linux, a zip for Windows. Needs podman or docker.
# Set CONTAINER_ENGINE to choose one. The first run builds the image and downloads crates.
# dw-sound includes the web app; DW_WEB=0 leaves it out.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

engine="${CONTAINER_ENGINE:-$(command -v podman || command -v docker || true)}"
[ -n "$engine" ] || { echo "install podman or docker" >&2; exit 1; }
engine="$(basename "$engine")"

targets=("$@")
[ ${#targets[@]} -gt 0 ] || targets=(all)
steps=()
for t in "${targets[@]}"; do
  case "$t" in
    all)           steps+=("scripts/package-appimage.sh x86_64" "scripts/package-appimage.sh aarch64" "scripts/package-windows.sh") ;;
    linux-x86_64)  steps+=("scripts/package-appimage.sh x86_64") ;;
    linux-aarch64) steps+=("scripts/package-appimage.sh aarch64") ;;
    windows)       steps+=("scripts/package-windows.sh") ;;
    *) echo "unknown target: $t (linux-x86_64 | linux-aarch64 | windows | all)" >&2; exit 2 ;;
  esac
done

web="${DW_WEB:-1}"
[ "$web" = 0 ] || steps=("scripts/build-web.sh" "${steps[@]}")

image=digiwinds-build
"$engine" build -t "$image" -f packaging/Containerfile packaging

cache="$root/target/container-cargo-home"
# The container's node_modules are kept apart from the host's.
modules="$root/target/container-node-modules"
mkdir -p "$cache" "$modules" "$root/apps/web/node_modules" "$root/dist"
# Keep file ownership: rootless podman maps the user onto itself, docker needs --user.
if [ "$engine" = podman ]; then user_args=(--userns=keep-id); else user_args=(--user "$(id -u):$(id -g)"); fi

for step in "${steps[@]}"; do
  echo "== $step"
  "$engine" run --rm "${user_args[@]}" \
    -v "$root:/work:Z" -v "$cache:/cargo-home:Z" -v "$modules:/work/apps/web/node_modules:Z" \
    -e DW_WEB="$web" -e npm_config_cache=/cargo-home/npm -e NG_CLI_ANALYTICS=false \
    -e HOME=/tmp -e CARGO_HOME=/cargo-home -e CARGO_TARGET_DIR=/work/target/container \
    "$image" bash -c "$step"
done
ls -l "$root/dist"
