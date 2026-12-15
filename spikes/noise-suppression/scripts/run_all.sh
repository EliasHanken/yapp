#!/usr/bin/env bash
# Runs every candidate over the test sets and scores them. Never plays audio.
# Usage: scripts/run_all.sh <data_dir> <python>   (after prepare.py; from the crate dir)
set -euo pipefail
D="$1"; PY="$2"; B=target/release/ns; O="$D/out"
CANDS="webrtc-ns rnnoise dfn3 dfn3-skip dfn3-12db dfn3-24db"
mkdir -p "$O"
for s in mix vbd; do
    for c in $CANDS; do "$B" process "$c" "$D/sets/$s/noisy" "$O/$s/$c"; done
done > "$O/timing-process.jsonl"
for s in mix vbd; do
    "$PY" -I scripts/evaluate.py "$D/sets/$s" "$O/$s" $CANDS > "$O/$s-table.md" 2>/dev/null
done
E="$D/sets/echo"
mkdir -p "$O/echo"
for ns in none rnnoise dfn3-24db dfn3; do
    mkdir -p "$O/echo/aec+$ns+agc" "$O/echo/aec+$ns"
    for clip in "$E"/mic/*.wav; do
        k="$(basename "$clip")"
        "$B" pipeline "$ns" "$clip" "$E/render/$k" "$O/echo/aec+$ns+agc/$k" "$O/echo/aec+$ns/$k"
    done
done > "$O/echo/timing-pipeline.jsonl"
"$B" process webrtc-ns "$E/mic" "$O/echo/webrtc-ns-only" > /dev/null
"$B" process dfn3 "$E/mic" "$O/echo/dfn3-only" > /dev/null
"$PY" -I scripts/echo_eval.py "$E" \
    "WebRTC NS alone (no AEC)=$O/echo/webrtc-ns-only" "DFN3 alone (no AEC)=$O/echo/dfn3-only" \
    "AEC=$O/echo/aec+none" "AEC -> RNNoise=$O/echo/aec+rnnoise" \
    "AEC -> DFN3 24 dB=$O/echo/aec+dfn3-24db" "AEC -> DFN3=$O/echo/aec+dfn3" > "$O/echo-table.md"
