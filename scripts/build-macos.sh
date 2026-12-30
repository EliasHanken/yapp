#!/usr/bin/env bash
# Builds the programs of YAPP.app as they ship, unsigned: for scripts/release-macos.sh on the
# founder's Mac, and for desktop-release.yml on GitHub. One place, so both build the same.
#
#   scripts/build-macos.sh [--shaders-at-launch] <folder>
#
# The folder is made anew and gets yapp-gpui (the app), yapp-term, yapp-game, yapp-panel, and
# yapp-gpui's symbols (yapp-desktop.dSYM), which never ship.
#
# --shaders-at-launch does without Xcode's Metal Toolchain: slower to start, never released.
#
# Environment: YAPP_UPDATE_SOURCE, YAPP_UPDATE_KEY, YAPP_UPDATE_NEXT_KEY and YAPP_TEAM_ID are
# compiled in as they are (whoever calls has checked them); CARGO_BUILD_JOBS (default 4).
set -euo pipefail
cd "$(dirname "$0")/.."

# What ships uses Metal shaders compiled at build time.
features=(--no-default-features)
[ "${1:-}" != --shaders-at-launch ] || { features=(); shift; }
[ $# -eq 1 ] || { echo "usage: scripts/build-macos.sh [--shaders-at-launch] <folder>" >&2; exit 2; }
to=$1
[ ! -e "$to" ] || { echo "$to is there already" >&2; exit 1; }
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"

scripts/libwebrtc.sh >/dev/null
nice -n 19 cargo build --profile dist --locked -p yapp-desktop -p yapp-term ${features[@]+"${features[@]}"}
# By itself: built together, the app would get parts of crates only the web view needs.
nice -n 19 cargo build --profile dist-game --locked -p yapp-game
nice -n 19 cargo build --profile dist-panel --locked -p yapp-panel --bin yapp-panel

mkdir -p "$to"
cp target/dist/yapp-desktop "$to/yapp-gpui"
cp target/dist/yapp-term "$to/yapp-term"
cp target/dist-game/yapp-game "$to/yapp-game"
cp target/dist-panel/yapp-panel "$to/yapp-panel"
cp -RL target/dist/yapp-desktop.dSYM "$to/yapp-desktop.dSYM"   # cargo leaves a link
