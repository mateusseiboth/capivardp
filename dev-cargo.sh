#!/bin/sh
# Run cargo inside the Flatpak build environment (GNOME SDK + the FreeRDP
# built by the manifest), so the C bridge compiles against the same headers.
#   ./dev-cargo.sh check | build | test | clippy ...
set -e
cd "$(dirname "$0")"
MANIFEST=io.github.mateusseiboth.CapivaRDP.yml
if [ ! -d build-deps/files/include/freerdp3 ]; then
  echo ">> preparando build-deps (dependências nativas, só na primeira vez)..." >&2
  flatpak run --user org.flatpak.Builder --user --force-clean --stop-at=capivardp \
    --state-dir=.flatpak-builder build-deps "$MANIFEST" >&2
fi
mkdir -p "$HOME/.cache/capivardp-cargo"
exec flatpak build --filesystem="$PWD" --filesystem="$HOME/.cache/capivardp-cargo" --share=network \
  --env=CARGO_HOME="$HOME/.cache/capivardp-cargo" \
  --env=PATH=/usr/lib/sdk/rust-stable/bin:/app/bin:/usr/bin \
  --env=PKG_CONFIG_PATH=/app/lib/pkgconfig:/app/share/pkgconfig \
  build-deps sh -c 'cd "$0" && exec cargo "$@"' "$PWD" "$@"
