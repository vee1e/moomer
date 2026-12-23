#!/bin/bash
# Required parameters:
# @raycast.schemaVersion 1
# @raycast.title Moomer
# @raycast.mode silent
# @raycast.packageName Moomer
# @raycast.icon 🔍
# @raycast.description Screenshot + zoom overlay (boomer-style)
#
# Keep ~/.local/bin/moomer in sync with `make install`.
# Prefer absolute path so Raycast's limited PATH still finds it.

set -euo pipefail

BIN="${MOOMER_BIN:-$HOME/.local/bin/moomer}"

# Detach from Raycast's process group so the GUI keeps running after the
# script command "finishes". Raycast otherwise may kill the process tree.
if command -v nohup >/dev/null 2>&1; then
  nohup "$BIN" >>/tmp/moomer.raycast.out 2>&1 &
  disown || true
else
  "$BIN" >>/tmp/moomer.raycast.out 2>&1 &
fi

# Raycast silent mode just needs a quick exit.
exit 0
