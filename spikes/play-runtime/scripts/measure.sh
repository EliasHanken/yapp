#!/usr/bin/env bash
# YAPP Play slice 0: every measurement of the spike, on this machine.
#
#   scripts/measure.sh <machine> sizes headless windowed
#
# <machine> names the results folder (results/<machine>/), as in docs/benchmarks:
# mac-m5pro, ci-linux-x64, ci-windows-x64. Stages, in this order the first time:
#
#   sizes     build one binary per engine (out/bin/) and record its size
#   headless  load times, frame times, the sandbox tests and start-up, without a window
#   windowed  the pop-out window and the embedded view. Opens windows for about three
#             minutes, floating above other windows (macOS doesn't draw covered ones)
#             but never taking the keyboard; needs an unlocked screen (a virtual one
#             will do: xvfb-run). BEHIND=1 keeps them behind every other window
#             instead, for trying the modes out while someone is using the screen;
#             its results go to windowed-behind.jsonl and don't count.
#   hardened  macOS only: which engines run under the hardened runtime the app ships
#             with, and with which entitlement
#   pulley-tail  Pulley built with its opt-in tail-call loop (its own target folder)
#
# VARIANTS overrides which feature sets `sizes` builds. One cargo command runs at a time.
set -euo pipefail
cd "$(dirname "$0")/.."
machine="$1"; shift
out="results/$machine"
mkdir -p "$out"
ext=""
case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) ext=".exe" ;; esac
python=python3
command -v python3 >/dev/null 2>&1 || python=python
bin() { echo "out/bin/yapp-play-spike-$1$ext"; }
# Run a measurement; if it fails, say so in the results and go on with the others.
try() {
  local code=0
  "$@" || code=$?
  if [ "$code" != 0 ]; then
    printf '{"kind":"failed","command":"%s","exit":%s}\n' "$(echo "$*" | tr '"\\' "'/")" "$code"
  fi
}

describe_machine() {
  {
    echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo "uname: $(uname -srm)"
    case "$(uname -s)" in
      Darwin) echo "cpu: $(sysctl -n machdep.cpu.brand_string), $(sysctl -n hw.ncpu) cores, $(( $(sysctl -n hw.memsize) >> 30 )) GiB"
              echo "os: macOS $(sw_vers -productVersion)" ;;
      Linux)  echo "cpu: $(grep -m1 'model name' /proc/cpuinfo | cut -d: -f2 | xargs), $(nproc) cores, $(awk '/MemTotal/ {printf "%d", $2/1048576}' /proc/meminfo) GiB"
              echo "os: $(. /etc/os-release && echo "$PRETTY_NAME")" ;;
      *)      echo "cpu: ${PROCESSOR_IDENTIFIER:-unknown}, ${NUMBER_OF_PROCESSORS:-?} cores"
              echo "os: $(cmd.exe //c ver 2>/dev/null | tr -d '\r' | grep -v '^$' || true)" ;;
    esac
    echo "rustc: $(rustc -V)"
    echo "commit: $(git rev-parse --short HEAD 2>/dev/null || echo unknown)"
  } > "$out/machine.txt"
}

for stage in "$@"; do
  case "$stage" in
    sizes)
      describe_machine
      rm -f "$out/sizes.jsonl"
      # shellcheck disable=SC2086
      scripts/sizes.sh "$out/sizes.jsonl" ${VARIANTS:-wasmi wasmtime-native wasmtime-parallel wasmtime-pulley wasmtime-precompiled wasmtime-defaults wasmi,window wasmtime-native,window wasmtime-pulley,window}
      ;;
    headless)
      export YAPP_PLAY_PRECOMPILED="$PWD/precompiled"
      {
        "$(bin wasmi)" bench
        "$(bin wasmi)" sandbox
        "$(bin wasmi)" launch --runs 21 -- first-frame
        "$(bin wasmtime-native)" bench
        "$(bin wasmtime-native)" sandbox
        "$(bin wasmtime-native)" launch --runs 21 -- first-frame
        if [ -x "$(bin wasmtime-parallel)" ]; then
          "$(bin wasmtime-parallel)" bench
          "$(bin wasmtime-parallel)" launch --runs 21 -- first-frame
        fi
        "$(bin wasmtime-pulley)" bench
        "$(bin wasmtime-pulley)" sandbox --pulley
        "$(bin wasmtime-pulley)" launch --runs 21 -- first-frame
        # A build with no compiler runs what the one above compiled for it.
        "$(bin wasmtime-pulley)" precompile >&2
        "$(bin wasmtime-precompiled)" bench
        "$(bin wasmtime-precompiled)" sandbox --pulley
        "$(bin wasmtime-precompiled)" launch --runs 21 -- first-frame
      } > "$out/headless.jsonl"
      ;;
    windowed)
      cargo build --release -p play-spike-embed-host
      host="target/release/play-spike-embed-host$ext"
      native="$(bin wasmtime-native+window)"
      front="--in-front"; results="$out/windowed.jsonl"
      if [ -n "${BEHIND:-}" ]; then front=""; results="$out/windowed-behind.jsonl"; fi
      {
        try "$native" launch --runs 11 -- window $front --exit-after-first-frame
        try "$python" scripts/sample.py -- "$native" window $front --seconds 10 --sprites 2000
        try "$python" scripts/sample.py -- "$native" window $front --seconds 10 --sprites 20000
        for other in wasmtime-pulley+window wasmi+window; do
          if [ -x "$(bin "$other")" ]; then
            try "$python" scripts/sample.py -- "$(bin "$other")" window $front --seconds 10 --sprites 2000
          fi
        done
        for mode in alone popout shm pipe; do
          try "$python" scripts/sample.py -- "$host" --mode "$mode" --play "$native" --seconds 12 $front
        done
        # The game with no GPU: its draw list painted by the app. With the JIT, and with
        # the interpreter, whose binary would be the small one.
        for sprites in 2000 20000; do
          for draw in quads images; do
            try "$python" scripts/sample.py -- "$host" --mode drawlist --draw "$draw" --sprites "$sprites" \
              --play "$native" --seconds 12 $front
          done
        done
        try "$python" scripts/sample.py -- "$host" --mode drawlist --draw quads --sprites 2000 \
          --play "$(bin wasmi)" --seconds 12 $front
      } > "$results"
      ;;
    hardened)
      work="out/hardened"
      rm -rf "$work" && mkdir -p "$work"
      entitlement() {
        printf '<?xml version="1.0" encoding="UTF-8"?>\n<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n<plist version="1.0"><dict><key>%s</key><true/></dict></plist>\n' "$1" > "$work/$1.entitlements"
      }
      entitlement com.apple.security.cs.allow-jit
      entitlement com.apple.security.cs.allow-unsigned-executable-memory
      {
        for engine in wasmi wasmtime-pulley wasmtime-native; do
          for with in none com.apple.security.cs.allow-jit com.apple.security.cs.allow-unsigned-executable-memory; do
            # Only the native compiler needs to be asked about entitlements.
            if [ "$with" != none ] && [ "$engine" != wasmtime-native ]; then continue; fi
            copy="$work/$engine-$with"
            cp "$(bin "$engine")" "$copy"
            if [ "$with" = none ]; then
              codesign --force --options runtime --sign - "$copy" 2>/dev/null
            else
              codesign --force --options runtime --entitlements "$work/$with.entitlements" --sign - "$copy" 2>/dev/null
            fi
            code=0
            "$copy" first-frame > "$work/out.txt" 2>&1 || code=$?
            printf '{"kind":"hardened-runtime","engine":"%s","entitlement":"%s","exit":%s,"ran":%s}\n' \
              "$engine" "$with" "$code" "$(grep -q first-frame "$work/out.txt" && echo true || echo false)"
          done
        done
      } > "$out/hardened.jsonl"
      ;;
    pulley-tail)
      # pulley-interpreter's src/interp/tail_loop.rs: faster, off by default because
      # stable Rust doesn't guarantee the tail calls it relies on.
      RUSTFLAGS="--cfg pulley_assume_llvm_makes_tail_calls" CARGO_TARGET_DIR=target-tail \
        cargo build --release -p yapp-play-spike --no-default-features --features wasmtime-pulley
      cp "target-tail/release/yapp-play-spike$ext" "$(bin wasmtime-pulley-tail)"
      "$(bin wasmtime-pulley-tail)" bench > "$out/pulley-tail.jsonl"
      ;;
    *) echo "unknown stage: $stage" >&2; exit 2 ;;
  esac
done
