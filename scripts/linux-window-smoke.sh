#!/usr/bin/env bash
# Starts the real desktop app on Linux and checks that it opens a window and draws in it,
# on X11 (Xvfb) and on Wayland (sway, headless), with Mesa's software Vulkan driver; and
# that with no display it says so and ends.
#
#   scripts/linux-window-smoke.sh [app] [screenshots]
#
# `app` is the binary or AppImage to start (built in debug when left out), `screenshots`
# the folder for what each display showed (default: target/window-smoke). The app gets an
# empty home, no D-Bus and a server address where nothing listens, so it shows its sign-in
# screen: no server, microphone, camera or keychain. Run in CI by
# .github/actions/linux-window-smoke, which installs the tools.
# shellcheck disable=SC2329 # x11_* and wayland_* are called by name, in check()
set -euo pipefail
cd "$(dirname "$0")/.."

# For a display to start, and for the window to show: a busy runner is slow, and draws in
# software.
seconds=60
if [ $# -ge 1 ]; then
    app=$(realpath "$1")
else
    cargo build --locked -p yapp-gpui
    app=$PWD/target/debug/yapp-gpui
fi
shots=${2:-target/window-smoke}
mkdir -p "$shots"
for tool in setsid Xvfb xwininfo xwd xwdtopnm pnmtopng sway swaymsg grim jq python3; do
    command -v "$tool" >/dev/null || { echo "window smoke: $tool is missing" >&2; exit 2; }
done

work=$(mktemp -d)
app_pid='' display_pid=''
# Each program leads its own process group: an AppImage runs the app as its child.
stop() { # pid
    [ -n "$1" ] || return 0
    kill -- "-$1" 2>/dev/null || true
    for _ in $(seq 20); do kill -0 -- "-$1" 2>/dev/null || break; sleep 0.1; done
    kill -9 -- "-$1" 2>/dev/null || true
    wait "$1" 2>/dev/null || true
}
finish() { stop "$app_pid"; stop "$display_pid"; app_pid='' display_pid=''; }
trap 'finish; rm -rf "$work"' EXIT

# Nothing of the caller's session reaches the app or the displays.
clean_env() { # home, then the command
    local home=$1; shift
    mkdir -p "$home/run" && chmod 0700 "$home/run"
    exec setsid env -i PATH="$PATH" LANG=C.UTF-8 HOME="$home" XDG_RUNTIME_DIR="$home/run" "$@"
}

x11_start() { # home
    (clean_env "$1" Xvfb -displayfd 3 -screen 0 1280x900x24 -nolisten tcp 3>"$work/x11-display" \
        >"$work/x11-display.log" 2>&1) &
    display_pid=$!
    for _ in $(seq $((seconds * 10))); do
        [ -s "$work/x11-display" ] && break
        kill -0 "$display_pid" 2>/dev/null || break
        sleep 0.1
    done
    [ -s "$work/x11-display" ] || return 1
    display=:$(cat "$work/x11-display")
    display_env=(DISPLAY="$display")
}
# The display has no other client, so any window that's shown is the app's.
x11_window() {
    local id
    for id in $(xwininfo -display "$display" -root -children | awk '$1 ~ /^0x/ { print $1 }'); do
        xwininfo -display "$display" -id "$id" 2>/dev/null \
            | awk '/Width:/ { w = $2 } /Height:/ { h = $2 } /IsViewable/ { v = 1 }
                   END { exit !(v && w >= 400 && h >= 300) }' && return 0
    done
    return 1
}
x11_shot() { xwd -display "$display" -root -silent | xwdtopnm 2>/dev/null; }

wayland_start() { # home
    # No bar, borders or background: every pixel that isn't one flat color is the app's.
    printf 'xwayland disable\ndefault_border none\nseat * hide_cursor 1\n' > "$work/sway.conf"
    socket=$1/run/sway.sock
    (clean_env "$1" WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman \
        SWAYSOCK="$socket" sway -c "$work/sway.conf" >"$work/wayland-display.log" 2>&1) &
    display_pid=$!
    local found=''
    for _ in $(seq $((seconds * 10))); do
        found=$(find "$1/run" -name 'wayland-*' -type s 2>/dev/null | head -n1)
        [ -n "$found" ] && [ -S "$socket" ] && break
        kill -0 "$display_pid" 2>/dev/null || break
        sleep 0.1
    done
    [ -n "$found" ] || return 1
    wayland_dir=$1/run wayland_name=$(basename "$found")
    display_env=(WAYLAND_DISPLAY="$wayland_name")
}
wayland_window() {
    swaymsg -s "$socket" -t get_tree \
        | jq -e '[.. | objects | select(.pid? and .visible? and .rect.width >= 400 and .rect.height >= 300)] | length > 0' >/dev/null
}
wayland_shot() { XDG_RUNTIME_DIR=$wayland_dir WAYLAND_DISPLAY=$wayland_name grim -t ppm -; }

# A window that opened but drew nothing is one flat color. The sign-in screen has a card,
# fields, a button and smoothed text: dozens of colors, and text's many short runs of them.
drew() { # ppm
    python3 - "$1" <<'PY'
import re, sys
data = open(sys.argv[1], "rb").read()
# netpbm's raw gray or color pictures, with 8 or 16 bits a sample.
head = re.match(rb"P([56])\s+(?:#.*\n)*(\d+)\s+(\d+)\s+(\d+)\s", data)
if not head:
    sys.exit(f"no picture, but {data[:40]!r}")
width, height = int(head[2]), int(head[3])
size = (3 if head[1] == b"6" else 1) * (1 if int(head[4]) < 256 else 2)
pixels = data[head.end():]
colors, busiest = set(), 0
for y in range(height):
    row = pixels[y * width * size:(y + 1) * width * size]
    line = [row[x:x + size] for x in range(0, len(row), size)]
    colors.update(line)
    busiest = max(busiest, sum(a != b for a, b in zip(line, line[1:])))
print(f"{width}x{height}, {len(colors)} colors, {busiest} changes of color in the busiest row")
sys.exit(not (len(colors) >= 32 and busiest >= 40))
PY
}

app_start() { # its home's name, then its display's environment
    local name=$1; shift
    (clean_env "$work/$name" "$@" DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent \
        DBUS_SYSTEM_BUS_ADDRESS=unix:path=/nonexistent APPIMAGE_EXTRACT_AND_RUN=1 \
        YAPP_SERVER=http://127.0.0.1:9 YAPP_DATA_DIR="$work/$name/data" YAPP_TOKEN_STORE=file \
        RUST_LOG=warn,yapp_gpui=info,gpui_renderer_wgpu=info RUST_BACKTRACE=1 \
        "$app" >"$work/$name-app.log" 2>&1) &
    app_pid=$!
}

# With no display the app says so and ends, rather than run on unseen.
check_no_display() {
    echo "==> no display"
    app_start none
    for _ in $(seq "$seconds"); do
        kill -0 "$app_pid" 2>/dev/null || break
        sleep 1
    done
    if ! kill -0 "$app_pid" 2>/dev/null && grep "can't open a window" "$work/none-app.log"; then
        echo "ok: it says why and ends"
        finish; return 0
    fi
    echo "--- the app's output"; tail -n 60 "$work/none-app.log"
    echo "::error::window smoke, no display: the app didn't say why it can't open a window and end"
    finish; return 1
}

check() { # x11 | wayland
    local kind=$1 home=$work/$1 saw="no window" status
    echo "==> $kind"
    mkdir -p "$home"
    if ! "${kind}_start" "$home"; then
        cat "$work/$kind-display.log"
        echo "window smoke, $kind: the display itself didn't start" >&2; exit 2
    fi
    app_start "$kind" "${display_env[@]}"
    for _ in $(seq "$seconds"); do
        sleep 1
        if ! kill -0 "$app_pid" 2>/dev/null; then
            status=0; wait "$app_pid" || status=$?
            saw="the app ended by itself (exit $status)"; app_pid=''
            break
        fi
        "${kind}_window" || continue
        "${kind}_shot" > "$work/$kind.ppm" || { saw="a window, no picture of it"; continue; }
        if saw=$(drew "$work/$kind.ppm"); then
            pnmtopng "$work/$kind.ppm" > "$shots/$kind.png" 2>/dev/null
            echo "ok: a window, drawn: $saw"
            grep -h 'Selected GPU' "$work/$kind-app.log" || true
            finish; return 0
        fi
        saw="a window, but blank: $saw"
    done
    [ -s "$work/$kind.ppm" ] && pnmtopng "$work/$kind.ppm" > "$shots/$kind.png" 2>/dev/null
    echo "--- the app's output"; tail -n 60 "$work/$kind-app.log"
    if [ -n "$app_pid" ]; then echo "--- the app is still running"; fi
    echo "::error::window smoke, $kind: $saw"
    finish; return 1
}

failed=0
check x11 || failed=1
check wayland || failed=1
check_no_display || failed=1
exit "$failed"
