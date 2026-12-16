#!/bin/sh
# Every scenario in docs/research/screen-capture.md, one after another (about 9 minutes).
# Needs the spike's LiveKit running (see the doc) and a release build.
set -e
cd "$(dirname "$0")/.."
m() { python3 -I scripts/measure.py "$@" --seconds 40 > /dev/null; echo "done: $1"; }
m baseline-layers --capture none
m sck-h264-30 --capture sck --codec h264 --fps 30
m sck-h264-60 --capture sck --codec h264 --fps 60
m sck-vp8-30 --capture sck --codec vp8 --fps 30
m sck-vp8-60 --capture sck --codec vp8 --fps 60
m sdk-h264-30 --capture sdk --codec h264 --fps 30
m sdk-h264-60 --capture sdk --codec h264 --fps 60
m sck-h264-60-metal --capture sck --codec h264 --fps 60 --metal-check
m sck-h264-60-surface --capture sck --codec h264 --fps 60 --watch-window --draw surface
m sck-h264-60-image --capture sck --codec h264 --fps 60 --watch-window --draw image
m sck-vp8-60-image --capture sck --codec vp8 --fps 60 --watch-window --draw image
