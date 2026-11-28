#!/bin/sh
# Generates cargo-sources.json (offline Flatpak build) from Cargo.lock.
# Only crates.io dependencies are supported (no git sources).
set -e
cd "$(dirname "$0")"
awk '
function flush() {
  if (name != "" && src ~ /^registry\+/ && sum != "") {
    if (n++) printf ",\n";
    printf "  {\n    \"type\": \"archive\",\n    \"archive-type\": \"tar-gzip\",\n";
    printf "    \"url\": \"https://static.crates.io/crates/%s/%s-%s.crate\",\n", name, name, ver;
    printf "    \"sha256\": \"%s\",\n", sum;
    printf "    \"dest\": \"cargo/vendor/%s-%s\"\n  },\n", name, ver;
    printf "  {\n    \"type\": \"inline\",\n";
    printf "    \"contents\": \"{\\\"package\\\": \\\"%s\\\", \\\"files\\\": {}}\",\n", sum;
    printf "    \"dest\": \"cargo/vendor/%s-%s\",\n", name, ver;
    printf "    \"dest-filename\": \".cargo-checksum.json\"\n  }";
  }
  name = ""; ver = ""; src = ""; sum = "";
}
BEGIN { print "["; n = 0 }
/^\[\[package\]\]/ { flush(); next }
/^name = /     { gsub(/"/, "", $3); name = $3 }
/^version = /  { gsub(/"/, "", $3); ver = $3 }
/^source = /   { gsub(/"/, "", $3); src = $3 }
/^checksum = / { gsub(/"/, "", $3); sum = $3 }
END {
  flush();
  if (n) printf ",\n";
  printf "  {\n    \"type\": \"inline\",\n";
  printf "    \"contents\": \"[source.vendored-sources]\\ndirectory = \\\"cargo/vendor\\\"\\n\\n[source.crates-io]\\nreplace-with = \\\"vendored-sources\\\"\\n\",\n";
  printf "    \"dest\": \"cargo\",\n    \"dest-filename\": \"config.toml\"\n  }\n]\n";
}' Cargo.lock > cargo-sources.json
echo "cargo-sources.json: $(grep -c '"archive"' cargo-sources.json) crates"
