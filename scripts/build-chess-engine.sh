#!/usr/bin/env bash
# Builds the chess engine that the five computers play with (docs/plans/2026-12-26-chess.md,
# section 6): Patricia 5.1, MIT, from the one commit named here. On Linux, for the processor
# it runs on.
#
#   scripts/build-chess-engine.sh out/chess
#
# It leaves the program and the licences that have to go along: Patricia's, and Fathom's,
# which is inside it. Needs git and clang++ (Ubuntu: `apt install clang`).
set -euo pipefail

out=${1:?usage: scripts/build-chess-engine.sh DIRECTORY}
from=${YAPP_CHESS_ENGINE_FROM:-https://github.com/Adam-Kulju/Patricia}
commit=f1ee4273c6e6068bd6ec0d53ca91c1c391543f85

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# By its commit, so a tag that moves changes nothing here.
git init -q "$tmp"
git -C "$tmp" fetch -q --depth 1 "$from" "$commit"
git -C "$tmp" checkout -q --detach FETCH_HEAD
[ "$(git -C "$tmp" rev-parse HEAD)" = "$commit" ] || { echo "not $commit" >&2; exit 1; }

# Our one change: its first table is 1 MB. As it comes it's 32 MB, made before anybody can
# say `Hash`, and kept: eight games would take 302 MB instead of 54 (#841).
utils=$tmp/engine/src/utils.h
# Its file ends its lines the Windows way.
was='^uint64_t TT_size = (1 << 20);'
grep -q "$was" "$utils" || { echo "its table isn't where it was" >&2; exit 1; }
sed -i "s|$was|uint64_t TT_size = (1ull << 20) / sizeof(TTBucket);|" "$utils"

case $(uname -m) in
    # Any Intel or AMD processor since about 2013 to 2015 (AVX2).
    x86_64) cpu=(-march=x86-64-v3) ;;
    aarch64) cpu=(-march=armv8-a) ;;
    *) echo "no chess engine for $(uname -m)" >&2; exit 1 ;;
esac
# Linked to the system's own glibc and C++ library, as the server is, so neither is handed out with
# it: glibc's licence (LGPL) asks more of a program that has it inside.
(cd "$tmp/engine" && "${CXX:-clang++}" -O3 -std=c++20 -ffast-math -pthread "${cpu[@]}" \
    src/patricia.cpp src/fathom/src/tbprobe.c -o patricia -lm)
strip "$tmp/engine/patricia"

# It plays a move, or it isn't one. It thinks beside reading, so `quit` waits.
said=$( (printf 'uci\nsetoption name Hash value 1\nsetoption name Skill_Level value 1\nucinewgame\nposition startpos moves e2e4\ngo depth 3 movetime 500\n'; sleep 2; echo quit) \
    | timeout 20 "$tmp/engine/patricia" | grep '^bestmove [a-h][1-8][a-h][1-8]') \
    || { echo "the engine gave no move" >&2; exit 1; }

mkdir -p "$out"
install -m 0755 "$tmp/engine/patricia" "$out/patricia"
{
    echo "Patricia 5.1, commit $commit, https://github.com/Adam-Kulju/Patricia"
    echo "Changed by YAPP: the size of its first table. Built by scripts/build-chess-engine.sh."
    echo
    cat "$tmp/LICENSE"
    echo
    echo "---- Fathom, inside it ----"
    echo
    cat "$tmp/engine/src/fathom/LICENSE.txt"
} > "$out/LICENCES.txt"
chmod 0644 "$out/LICENCES.txt"
echo "$out/patricia: $said"
