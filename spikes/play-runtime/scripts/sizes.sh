#!/usr/bin/env bash
# Build the spike's host once per engine and record each binary's size.
#
#   scripts/sizes.sh results/<machine>/sizes.jsonl wasmi wasmtime-native wasmi,window ...
#
# Each argument is a feature set (host/Cargo.toml). The binaries are kept in out/bin/ for
# the other measurements. Sizes: as the release profile leaves it (debug info stripped,
# symbols kept, like the app), fully stripped, and the stripped file gzipped (roughly what
# a download costs). On Windows the linker keeps symbols in a separate .pdb, so the first
# two are the same.
set -euo pipefail
cd "$(dirname "$0")/.."
out="$1"; shift
mkdir -p out/bin "$(dirname "$out")"
ext=""
case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) ext=".exe" ;; esac

for features in "$@"; do
  name="${features//,/+}"
  cargo build --release -p yapp-play-spike --no-default-features --features "$features"
  bin="out/bin/yapp-play-spike-$name$ext"
  cp "target/release/yapp-play-spike$ext" "$bin"
  built=$(wc -c < "$bin" | tr -d ' ')
  cp "$bin" "$bin.stripped"
  if [ -z "$ext" ]; then strip "$bin.stripped" 2>/dev/null || true; fi
  stripped=$(wc -c < "$bin.stripped" | tr -d ' ')
  gzipped=$(gzip -9 -c "$bin.stripped" | wc -c | tr -d ' ')
  rm "$bin.stripped"
  printf '{"kind":"size","variant":"%s","bytes":%s,"stripped_bytes":%s,"gzip_bytes":%s}\n' \
    "$name" "$built" "$stripped" "$gzipped" | tee -a "$out"
done
