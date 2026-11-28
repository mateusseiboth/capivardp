#!/bin/sh
# Writes the Flathub submission manifest for a pushed release tag:
# same as the development manifest, but the app source is the git tag
# (with its commit) instead of the local directory.
#   build-aux/flathub/make-manifest.sh v0.1.0
set -e
TAG="${1:?uso: $0 <tag>}"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT="$ROOT/build-aux/flathub"
APP=io.github.mateusseiboth.CapivaRDP
URL=https://github.com/mateusseiboth/capivardp.git

COMMIT=$(git -C "$ROOT" ls-remote "$URL" "refs/tags/$TAG^{}" | cut -f1)
[ -n "$COMMIT" ] || COMMIT=$(git -C "$ROOT" ls-remote "$URL" "refs/tags/$TAG" | cut -f1)
[ -n "$COMMIT" ] || { echo "tag $TAG não encontrada no GitHub (faça git push --tags)" >&2; exit 1; }

awk -v url="$URL" -v tag="$TAG" -v commit="$COMMIT" '
  /^      - type: dir$/ { skip = 1;
    print "      - type: git";
    print "        url: " url;
    print "        tag: " tag;
    print "        commit: " commit;
    next }
  skip && /^        (path|skip):/ { next }
  skip && /^          - / { next }
  { skip = 0; print }
' "$ROOT/$APP.yml" > "$OUT/$APP.yml"
cp "$ROOT/cargo-sources.json" "$OUT/cargo-sources.json"
echo "Gerado: $OUT/$APP.yml (tag $TAG, commit $COMMIT)"
