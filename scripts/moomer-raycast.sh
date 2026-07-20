#!/bin/bash
# Required parameters:
# @raycast.schemaVersion 1
# @raycast.title Moomer
# @raycast.mode silent
# @raycast.packageName Moomer
# @raycast.icon 🔍
# @raycast.description Screenshot + zoom overlay (boomer-style)
#
# Keep the installed binary in sync after builds:
#   cp -f target/release/moomer ~/.local/bin/moomer

set -euo pipefail

BIN="${MOOMER_BIN:-$HOME/.local/bin/moomer}"
if [[ ! -x "$BIN" ]]; then
  BIN="$(cd "$(dirname "$0")/.." && pwd)/target/release/moomer"
fi

# Detach from Raycast so the GUI keeps running after the script exits.
nohup "$BIN" >>/tmp/moomer.raycast.out 2>&1 &
disown || true
exit 0
