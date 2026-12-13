#!/usr/bin/env bash
# Founder-run evidence on macOS or Linux (plan Task 16). Windows: scripts/xplat/run.ps1.
#
#   MACHINE=linux-local scripts/xplat/run.sh
#   SKIP_BENCH=1 scripts/xplat/run.sh       # build and test only
#
# Steps: prerequisites → cargo test → release builds of both desktop apps → fixture →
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

step "prerequisites ($OS, machine $MACHINE)"
missing=0
need() { # cmd hint
  if have "$1"; then echo "ok      $1"; else echo "MISSING $1 — $2"; missing=1; fi
}
need cargo "install rustup: https://rustup.rs, then 'rustup default stable'"
need node "install Node 26 (https://nodejs.org or your package manager / fnm / nvm)"
need pnpm "corepack enable && corepack prepare pnpm@latest --activate"
need zip "install zip (apt install zip / dnf install zip)"
if have docker && docker info >/dev/null 2>&1; then
  echo "ok      docker (Postgres-backed tests will run)"
  DOCKER=1
else
  echo "absent  docker — optional; Postgres-backed server tests will be SKIPPED"
  DOCKER=0
fi
if have node; then
  major="$(node -p 'process.versions.node.split(".")[0]')"
  [ "$major" -ge 26 ] || { echo "MISSING Node >= 26 (found $(node -v))"; missing=1; }
fi
if [ "$OS" = Linux ]; then
  # Tauri 2 (WebKitGTK 4.1) and GPUI (X11/Wayland/Vulkan; list taken from Zed's
  # script/linux — not yet verified on our side).
  PKGS_DEB="build-essential pkg-config libssl-dev libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev libxkbcommon-x11-dev libwayland-dev libx11-xcb-dev libxcb1-dev libfontconfig-dev libvulkan1 mesa-vulkan-drivers libasound2-dev"
  if have pkg-config; then
    for pc in webkit2gtk-4.1 xkbcommon-x11 wayland-client x11-xcb fontconfig vulkan; do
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
  exit 1
fi
record prerequisites ok

step "machine and toolchain"
rustc -Vv; node -v; pnpm -v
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

step "web tests (Tauri front end)"
( cd apps/desktop-tauri && pnpm install --frozen-lockfile && pnpm lint && pnpm test && pnpm exec tsc --noEmit ) \
  && record web pass || record web FAIL

step "release builds"
cargo build --release -p yapp-gpui -p yapp-bench -p yapp-cli && record build_gpui pass || record build_gpui FAIL
# The .app/.dmg bundle targets are macOS-only; elsewhere build the plain executable.
if [ "$OS" = Darwin ]; then TAURI_ARGS=""; else TAURI_ARGS="--no-bundle"; fi
( cd apps/desktop-tauri && pnpm tauri build $TAURI_ARGS ) && record build_tauri pass || record build_tauri FAIL

step "fixture"
if [ -f "$FIXTURE" ]; then
  echo "exists: $FIXTURE"
else
  ./target/release/yapp-cli fixture build --out "$FIXTURE" || true
fi
[ -f "$FIXTURE" ] && record fixture ok || record fixture FAIL
if have sha256sum; then sha256sum "$FIXTURE"; else shasum -a 256 "$FIXTURE"; fi

GPUI="$PWD/target/release/yapp-gpui"
if [ "$OS" = Darwin ]; then
  TAURI="$PWD/target/release/bundle/macos/YAPP Tauri prototype.app/Contents/MacOS/yapp-tauri"
  WEBKIT=--webkit
else
  TAURI="$PWD/target/release/yapp-tauri"
  WEBKIT=
fi

step "sizes"
for f in "$GPUI" "$TAURI"; do [ -f "$f" ] && ls -ln "$f"; done
ls -ln target/release/bundle/*/* 2>/dev/null | grep -Ev '^total' || true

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
  for app in gpui tauri; do
    exe="$GPUI"; extra=""
    [ "$app" = tauri ] && { exe="$TAURI"; extra="$WEBKIT"; }
    for mode in launch scroll switch; do
      runs=5; [ "$mode" = launch ] && runs=11
      ./target/release/yapp-bench desktop --app "$exe" --fixture "$FIXTURE" --machine "$MACHINE" \
        --runs "$runs" --mode "$mode" --out "$OUT/xplat-$STAMP-$app-$mode.json" $extra \
        && record "bench_${app}_$mode" pass || record "bench_${app}_$mode" FAIL
    done
  done
fi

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
echo "Done. Commit or send back the folder $OUT, then fill in docs/benchmarks/platform-results-template.md."
