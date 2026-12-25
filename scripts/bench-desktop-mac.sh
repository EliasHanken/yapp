#!/usr/bin/env bash
# Desktop (GPUI) benchmark matrix on macOS (docs/benchmarks/README.md, plan Task 14).
#
#   scripts/bench-desktop-mac.sh               # warm launch ×11, scroll ×5, switch ×5
#   COLD=1 scripts/bench-desktop-mac.sh        # also 5 cold launches (asks for sudo for `purge`)
#   MODES="switch" scripts/bench-desktop-mac.sh                          # only some modes
#   SPEC=v2 MODES="switch thread scroll" scripts/bench-desktop-mac.sh   # threads fixture
#
# SPEC picks the fixture (benchmarks/out/fixture-<spec>.sqlite3, built if missing); a
# spec other than v1 is named in the reports (<date>-gpui-v2-switch.json). `thread`
# (`--bench-thread`) needs v2. docs/benchmarks/threads.md compares v1 and v2.
#
# Needs an unlocked, awake screen (frame callbacks stop on a locked screen), power
# connected, other heavy apps closed. Writes raw reports to
# docs/benchmarks/raw/<machine>/<date>-<app>-<mode>.json plus an environment file.
set -euo pipefail
cd "$(dirname "$0")/.."

MACHINE="${MACHINE:-mac-m5pro}"
DATE="$(date +%Y-%m-%d)"
OUT="docs/benchmarks/raw/$MACHINE"
SPEC="${SPEC:-v1}"
MODES="${MODES:-launch scroll switch}"
FIXTURE="$PWD/benchmarks/out/fixture-$SPEC.sqlite3"
# What ships (Cargo.toml, `[profile.dist]`). Reports up to 2026-12-24 are of `yapp-gpui` built
# with `--release`, all of it for speed.
GPUI="$PWD/target/dist/yapp-desktop"
BENCH="$PWD/target/release/yapp-bench"

if ioreg -n Root -d1 -a | grep -A1 CGSSessionScreenIsLocked | grep -q '<true/>'; then
  echo "The screen is locked: frame callbacks do not run, results would be invalid." >&2
  exit 1
fi
if pmset -g batt | grep -q "Battery Power"; then
  echo "On battery; connect power." >&2
  exit 1
fi

# Precompiled Metal shaders when Xcode's Metal Toolchain is installed (what a shipped
# build uses); otherwise GPUI compiles them at startup and launch numbers are inflated.
if xcodebuild -showComponent MetalToolchain 2>/dev/null | grep -q "Status: installed"; then
  SHADERS="precompiled (--no-default-features)"; GPUI_FEATURES=(--no-default-features)
else
  SHADERS="runtime (default feature)"; GPUI_FEATURES=()
fi

echo "==> build (as released), gpui shaders: $SHADERS"
cargo build --release -p yapp-bench -p yapp-cli
[ -f "$FIXTURE" ] || ./target/release/yapp-cli fixture build --spec "$SPEC" --out "$FIXTURE"
cargo build --profile dist -p yapp-desktop ${GPUI_FEATURES[@]+"${GPUI_FEATURES[@]}"}

mkdir -p "$OUT"
ENV="$OUT/$DATE-environment.txt"
[ "$SPEC" = v1 ] || ENV="$OUT/$DATE-$SPEC-environment.txt"
{
  echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "commit: $(git rev-parse HEAD)$(git diff --quiet || echo ' (dirty)')"
  echo "fixture sha256: $(shasum -a 256 "$FIXTURE" | cut -d' ' -f1)"
  echo "gpui shaders: $SHADERS — see docs/benchmarks/notes/gpui.md"
  rustc -Vv
  sw_vers
  system_profiler SPDisplaysDataType | grep -E "Resolution|Refresh|UI Looks like|Main Display" || true
  "$BENCH" machine
  echo "sizes (bytes):"
  stat -f "  %z %N" "$GPUI"
} | sed -e "s|$PWD/||g" -e "s|$HOME|~|g" > "$ENV"  # committed: no home path
echo "environment: $ENV"

run() { # app-name exe extra-harness-args...
  local name="$1" exe="$2"; shift 2
  [ "$SPEC" = v1 ] || name="$name-$SPEC"
  for mode in $MODES; do
    case "$mode" in
      launch) runs=11 ;;
      scroll | switch | thread) runs=5 ;;
      *) echo "unknown mode $mode" >&2; exit 1 ;;
    esac
    "$BENCH" desktop --app "$exe" --fixture "$FIXTURE" --machine "$MACHINE" --runs "$runs" \
      --mode "$mode" --out "$OUT/$DATE-$name-$mode.json" "$@"
  done
  if [ "${COLD:-0}" = 1 ]; then
    for i in 1 2 3 4 5; do
      sudo purge
      "$BENCH" desktop --app "$exe" --fixture "$FIXTURE" --machine "$MACHINE" --runs 1 \
        --mem-wait-s 1 --settle-s 1 --idle-s 1 --out "$OUT/$DATE-$name-cold-$i.json" "$@"
    done
  fi
}

echo "==> gpui";  run gpui "$GPUI"
echo "done: reports in $OUT"
