#!/bin/sh
# Run cargo inside the GNOME SDK (same toolchain/libs as the Flatpak build).
# Usage: ./dev-cargo.sh check | build | test | clippy ...
cd "$(dirname "$0")"
exec flatpak run --user --share=network --filesystem="$PWD" --filesystem="$HOME/.cache/capivardp-cargo" \
  --env=CARGO_HOME="$HOME/.cache/capivardp-cargo" \
  --env=PATH=/usr/lib/sdk/rust-stable/bin:/usr/bin \
  --command=cargo --cwd="$PWD" org.gnome.Sdk//51 "$@"
