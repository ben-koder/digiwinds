#!/usr/bin/env bash
# Builds the web app into apps/web/dist, for dw-sound's `web` feature.
# Needs Node 22.12 or later and the Rust target wasm32-unknown-unknown.
set -euo pipefail

cd "$(cd "$(dirname "$0")/../apps/web" && pwd)"
npm ci --no-audit --no-fund
npm run build
