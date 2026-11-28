#!/bin/sh
# Opens CapivaRDP with demo connections (your real ones are untouched) for
# taking store screenshots. Use Alt+Print for a window screenshot.
set -e
DIR="$HOME/.cache/capivardp-demo"
mkdir -p "$DIR"
cp "$(dirname "$0")/connections.json" "$DIR/connections.json"
# A separate D-Bus name is not needed: close any running CapivaRDP first.
flatpak kill io.github.mateusseiboth.CapivaRDP 2>/dev/null || true
exec flatpak run --env=CAPIVARDP_CONFIG_DIR="$DIR" io.github.mateusseiboth.CapivaRDP
