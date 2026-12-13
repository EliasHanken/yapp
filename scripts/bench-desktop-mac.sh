#!/usr/bin/env bash
# M0 desktop benchmark matrix on macOS (docs/benchmarks/README.md, plan Task 14).
#
#   scripts/bench-desktop-mac.sh               # warm launch ×11, scroll ×5, switch ×5, both apps
#   COLD=1 scripts/bench-desktop-mac.sh        # also 5 cold launches each (asks for sudo for `purge`)
#
# Needs an unlocked, awake screen (frame callbacks stop on a locked screen), power
# connected, and Safari and other WebKit apps closed. Writes raw reports to
# docs/benchmarks/raw/<machine>/<date>-<app>-<mode>.json plus an environment file.
set -euo pipefail
cd "$(dirname "$0")/.."

MACHINE="${MACHINE:-mac-m5pro}"
DATE="$(date +%Y-%m-%d)"
OUT="docs/benchmarks/raw/$MACHINE"
FIXTURE="$PWD/benchmarks/out/fixture-v1.sqlite3"
GPUI="$PWD/target/release/yapp-gpui"
TAURI="$PWD/target/release/bundle/macos/YAPP Tauri prototype.app/Contents/MacOS/yapp-tauri"
BENCH="$PWD/target/release/yapp-bench"

if ioreg -n Root -d1 -a | grep -A1 CGSSessionScreenIsLocked | grep -q '<true/>'; then
  echo "The screen is locked: frame callbacks do not run, results would be invalid." >&2
  exit 1
fi
if pgrep -xq Safari; then
  echo "Safari is running; close it (WebKit helpers would be misattributed)." >&2
  exit 1
fi
if pmset -g batt | grep -q "Battery Power"; then
  echo "On battery; connect power." >&2
  exit 1
fi
[ -f "$FIXTURE" ] || { echo "Missing $FIXTURE: run yapp-cli fixture build --out $FIXTURE" >&2; exit 1; }

# Precompiled Metal shaders when Xcode's Metal Toolchain is installed (what a shipped
# build uses); otherwise GPUI compiles them at startup and launch numbers are inflated.
if xcodebuild -showComponent MetalToolchain 2>/dev/null | grep -q "Status: installed"; then
  SHADERS="precompiled (--no-default-features)"; GPUI_FEATURES=(--no-default-features)
else
  SHADERS="runtime (default feature)"; GPUI_FEATURES=()
fi

echo "==> build (release), gpui shaders: $SHADERS"
cargo build --release -p yapp-bench
cargo build --release -p yapp-gpui ${GPUI_FEATURES[@]+"${GPUI_FEATURES[@]}"}
(cd apps/desktop-tauri && pnpm install --frozen-lockfile && pnpm tauri build)

mkdir -p "$OUT"
ENV="$OUT/$DATE-environment.txt"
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
  stat -f "  %z %N" "$GPUI" "$TAURI"
  du -sk "target/release/bundle/macos/YAPP Tauri prototype.app" | awk '{print "  " $1 " KiB tauri .app"}'
  ls -l target/release/bundle/dmg/*.dmg | awk '{print "  " $5 " tauri .dmg"}'
} | sed -e "s|$PWD/||g" -e "s|$HOME|~|g" > "$ENV"  # committed: no home path
echo "environment: $ENV"

run() { # app-name exe extra-harness-args...
  local name="$1" exe="$2"; shift 2
  "$BENCH" desktop --app "$exe" --fixture "$FIXTURE" --machine "$MACHINE" --runs 11 \
    --out "$OUT/$DATE-$name-launch.json" "$@"
  "$BENCH" desktop --app "$exe" --fixture "$FIXTURE" --machine "$MACHINE" --runs 5 --mode scroll \
    --out "$OUT/$DATE-$name-scroll.json" "$@"
  "$BENCH" desktop --app "$exe" --fixture "$FIXTURE" --machine "$MACHINE" --runs 5 --mode switch \
    --out "$OUT/$DATE-$name-switch.json" "$@"
  if [ "${COLD:-0}" = 1 ]; then
    for i in 1 2 3 4 5; do
      sudo purge
      "$BENCH" desktop --app "$exe" --fixture "$FIXTURE" --machine "$MACHINE" --runs 1 \
        --mem-wait-s 1 --settle-s 1 --idle-s 1 --out "$OUT/$DATE-$name-cold-$i.json" "$@"
    done
  fi
}

echo "==> gpui";  run gpui "$GPUI"
echo "==> tauri"; run tauri "$TAURI" --webkit
echo "done: reports in $OUT"
