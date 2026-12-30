#!/usr/bin/env bash
# Checks what scripts/build-macos.sh built, before it is packed on GitHub and again before
# scripts/release-macos.sh signs it: the four programs and nothing else, for Apple silicon,
# with the shaders and the update values of this release compiled in. It reads the files and
# never starts one.
#
#   scripts/check-macos-build.sh <folder>
#
# Environment: YAPP_UPDATE_SOURCE, YAPP_UPDATE_KEY and YAPP_TEAM_ID, and YAPP_UPDATE_NEXT_KEY
# if there is one: what the app must have been built with.
set -euo pipefail
[ $# -eq 1 ] || { echo "usage: scripts/check-macos-build.sh <folder>" >&2; exit 2; }
refuse() { echo "check-macos-build.sh: $*" >&2; exit 1; }
cd "$1"

[ "$(ls -A)" = "$(printf '%s\n' yapp-desktop.dSYM yapp-game yapp-gpui yapp-panel yapp-term)" ] \
    || refuse "not the four programs and the symbols: $(ls -A | tr '\n' ' ')"
[ -z "$(find . ! -type f ! -type d)" ] || refuse "a link, or something else that is no file"
for program in yapp-gpui yapp-term yapp-game yapp-panel; do
    [ -f "$program" ] && [ -x "$program" ] || refuse "$program is no program"
    [ "$(lipo -archs "$program")" = arm64 ] || refuse "$program isn't for Apple silicon alone"
    grep -qF "minos 11.0" <<<"$(vtool -show-build "$program")" \
        || refuse "$program doesn't start on macOS 11 (LSMinimumSystemVersion)"
    # What the game window's `trial` feature says as it starts (apps/game-window).
    ! grep -qaF "yapp-game: a trial, never for a release" "$program" \
        || refuse "$program is a trial build of the game window"
done

# Shaders compiled as it was built, not at each start.
grep -qaF MTLB yapp-gpui && ! grep -qaF "#include <metal_stdlib>" yapp-gpui \
    || refuse "the app compiles its shaders at every start (no Metal Toolchain?)"

built_with() { # name value
    [ -n "$2" ] || refuse "set $1"
    grep -qaF -e "$2" yapp-gpui || refuse "the app wasn't built with this $1"
}
built_with YAPP_UPDATE_SOURCE "${YAPP_UPDATE_SOURCE:-}"
built_with YAPP_UPDATE_KEY "${YAPP_UPDATE_KEY:-}"
built_with YAPP_TEAM_ID "${YAPP_TEAM_ID:-}"
[ -z "${YAPP_UPDATE_NEXT_KEY:-}" ] || built_with YAPP_UPDATE_NEXT_KEY "$YAPP_UPDATE_NEXT_KEY"

# The symbols are this app's, or a crash report can't be read.
uuid() { dwarfdump --uuid "$1" | awk '{ print $2 }'; }
[ -n "$(uuid yapp-gpui)" ] && [ "$(uuid yapp-gpui)" = "$(uuid yapp-desktop.dSYM)" ] \
    || refuse "the symbols aren't this app's"
echo "the macOS programs: ok"
