#!/usr/bin/env bash
# Founder-run evidence on macOS or Linux (plan Task 16). Windows: scripts/xplat/run.ps1.
#
#   MACHINE=linux-local scripts/xplat/run.sh
#   SKIP_BENCH=1 scripts/xplat/run.sh       # build and test only
#
# Steps: prerequisites → libwebrtc (scripts/libwebrtc.sh) → cargo test → release builds of both desktop apps → fixture →
# yapp-bench (launch, scroll, switch) for both apps. Everything lands in
# docs/benchmarks/raw/<machine>/ plus a zipped log. Nothing is uploaded anywhere.
set -uo pipefail
cd "$(dirname "$0")/../.."

OS="$(uname -s)"
case "$OS" in
  Darwin) DEFAULT_MACHINE=mac-m5pro ;;
  Linux) DEFAULT_MACHINE=linux-local ;;
  *) echo "Unsupported OS $OS (Windows: use scripts/xplat/run.ps1)"; exit 1 ;;
esac
MACHINE="${MACHINE:-$DEFAULT_MACHINE}"
STAMP="$(date +%Y-%m-%d-%H%M%S)"
OUT="docs/benchmarks/raw/$MACHINE"
LOG="$OUT/xplat-$STAMP.log"
SUMMARY="$OUT/xplat-$STAMP.json"
FIXTURE="$PWD/benchmarks/out/fixture-v1.sqlite3"
mkdir -p "$OUT" benchmarks/out
exec > >(tee "$LOG") 2>&1

STEPS="$(mktemp)"  # "key<TAB>result" lines (macOS ships bash 3.2: no associative arrays)
trap 'rm -f "$STEPS"' EXIT
step() { printf '\n==> %s\n' "$*"; }
record() { printf '%s\t%s\n' "$1" "$2" >>"$STEPS"; printf -- '--- %s: %s\n' "$1" "$2"; }
have() { command -v "$1" >/dev/null 2>&1; }
# Every exit goes through here, so even a run that stops early leaves a summary and a
# scrubbed log in the folder that gets committed or sent.
finish() { # exit code
  step "summary"
  {
    echo "{"
    echo "  \"schema\": 1, \"machine\": \"$MACHINE\", \"os\": \"$OS\", \"stamp\": \"$STAMP\","
    echo "  \"commit\": \"$(git rev-parse HEAD 2>/dev/null)$(git diff --quiet 2>/dev/null || echo ' (dirty)')\","
    echo "  \"steps\": {"
    awk -F'\t' '{ printf "%s    \"%s\": \"%s\"", (NR > 1 ? ",\n" : ""), $1, $2 } END { print "" }' "$STEPS"
    echo "  }"; echo "}"
  } > "$SUMMARY"
  cat "$SUMMARY"
  # The log is meant to be committed: drop the home path and host name first.
  USER_NAME="$(id -un 2>/dev/null || echo __nouser__)"
  HOST_NAME="$(hostname -s 2>/dev/null || echo __nohost__)"
  scrub() { sed -e "s|$HOME|~|g" -e "s|$HOST_NAME|<host>|g" -e "s|$USER_NAME|<user>|g"; }
  scrub <"$LOG" >"$LOG.tmp" && mv "$LOG.tmp" "$LOG"
  zip -jq "$LOG.zip" "$LOG" && echo "log: $LOG.zip"
  [ "$1" = 0 ] && echo "Done. Commit or send back the folder $OUT, then fill in docs/benchmarks/platform-results-template.md."
  exit "$1"
}

step "prerequisites ($OS, machine $MACHINE)"
missing=0
need() { # cmd hint
  if have "$1"; then echo "ok      $1"; else echo "MISSING $1 — $2"; missing=1; fi
}
need cargo "install rustup: https://rustup.rs, then 'rustup default stable'"
need zip "install zip (apt install zip / dnf install zip)"
if have docker && docker info >/dev/null 2>&1; then
  echo "ok      docker (Postgres-backed tests will run)"
  DOCKER=1
else
  echo "absent  docker — optional; Postgres-backed server tests will be SKIPPED"
  DOCKER=0
fi
if [ "$OS" = Linux ]; then
  # GPUI (X11/Wayland/Vulkan; list taken from Zed's script/linux — not yet verified
  # on our side).
  PKGS_DEB="build-essential pkg-config libssl-dev libxkbcommon-x11-dev libwayland-dev libx11-xcb-dev libxcb1-dev libfontconfig-dev libvulkan1 mesa-vulkan-drivers libasound2-dev"
  if have pkg-config; then
    for pc in xkbcommon-x11 wayland-client x11-xcb fontconfig vulkan; do
      if pkg-config --exists "$pc"; then echo "ok      pkg-config $pc"; else echo "MISSING pkg-config $pc"; missing=1; fi
    done
  else
    echo "MISSING pkg-config"; missing=1
  fi
  [ "$missing" = 1 ] && echo "Debian/Ubuntu: sudo apt install $PKGS_DEB"
  echo "session: ${XDG_SESSION_TYPE:-unknown} (record X11 vs Wayland in the results template)"
fi
if [ "$OS" = Darwin ]; then
  xcode-select -p >/dev/null 2>&1 && echo "ok      Xcode command line tools" || { echo "MISSING Xcode CLT — xcode-select --install"; missing=1; }
fi
if [ "$missing" = 1 ]; then
  record prerequisites missing
  echo "Install the missing prerequisites above and re-run."
  finish 1
fi
record prerequisites ok

step "libwebrtc (voice; downloaded once, checked against its SHA-256)"
if scripts/libwebrtc.sh; then
  record libwebrtc ok
else
  record libwebrtc FAIL
  echo "The tests and builds need libwebrtc. Fix the error above and re-run."
  finish 1
fi

step "machine and toolchain"
rustc -Vv
uname -srm
[ "$OS" = Darwin ] && sw_vers
[ -f /etc/os-release ] && cat /etc/os-release

step "cargo test --workspace"
if [ "$DOCKER" = 1 ]; then
  docker compose -f deployment/compose.dev.yaml up -d --wait
  export DATABASE_URL="postgres://yapp:yapp-dev-only@127.0.0.1:55532/yapp"
  cargo test --workspace && record tests pass || record tests FAIL
else
  echo "NOTICE: Docker absent — excluding yapp-server and its Postgres-backed tests."
  cargo test --workspace --exclude yapp-server && record tests "pass (server tests skipped: no docker)" || record tests FAIL
fi

step "release builds"
# Not what ships: that's `yapp-desktop` with `--profile dist`, smaller and much slower to
# build. Everybody measures this one, so the machines compare with each other.
cargo build --release -p yapp-gpui -p yapp-bench -p yapp-cli && record build_gpui pass || record build_gpui FAIL

step "fixture"
if [ -f "$FIXTURE" ]; then
  echo "exists: $FIXTURE"
else
  ./target/release/yapp-cli fixture build --out "$FIXTURE" || true
fi
[ -f "$FIXTURE" ] && record fixture ok || record fixture FAIL
if have sha256sum; then sha256sum "$FIXTURE"; else shasum -a 256 "$FIXTURE"; fi

GPUI="$PWD/target/release/yapp-gpui"

step "sizes"
[ -f "$GPUI" ] && ls -ln "$GPUI"

step "yapp-bench"
bench_ok=1
if [ "${SKIP_BENCH:-0}" = 1 ]; then
  record bench "skipped (SKIP_BENCH=1)"; bench_ok=0
elif [ "$OS" = Darwin ] && ioreg -n Root -d1 -a | grep -A1 CGSSessionScreenIsLocked | grep -q '<true/>'; then
  record bench "skipped (screen locked: frame callbacks do not run)"; bench_ok=0
elif [ "$OS" = Linux ] && [ -z "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]; then
  record bench "skipped (no display)"; bench_ok=0
fi
if [ "$bench_ok" = 1 ]; then
  ./target/release/yapp-bench machine | tee "$OUT/xplat-$STAMP-machine.json"
  for mode in launch scroll switch; do
    runs=5; [ "$mode" = launch ] && runs=11
    ./target/release/yapp-bench desktop --app "$GPUI" --fixture "$FIXTURE" --machine "$MACHINE" \
      --runs "$runs" --mode "$mode" --out "$OUT/xplat-$STAMP-gpui-$mode.json" \
      && record "bench_gpui_$mode" pass || record "bench_gpui_$mode" FAIL
  done
fi

finish 0
