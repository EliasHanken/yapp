#!/usr/bin/env bash
# Makes the trial of a program's sound (crates/media-livekit/examples/program_sound.rs) into a
# bundle of its own, for macOS lets a program record sound only if its bundle says what for.
# The bundle has a small window to talk through (scripts/program-sound-trial/), which starts the
# trial beside it. Starts nothing: it says how to.
#
# Usage: scripts/program-sound-trial.sh [folder]   where to put it (target/)
set -euo pipefail
cd "$(dirname "$0")/.."
into=$(cd "${1:-target}" && pwd)
app="$into/Sound trial 4.app"

scripts/libwebrtc.sh
cargo build --offline -p yapp-media-livekit --features testing --example program_sound
rm -rf "$app"
mkdir -p "$app/Contents/MacOS"
cp "${CARGO_TARGET_DIR:-target}/debug/examples/program_sound" "$app/Contents/MacOS/trial"
xcrun swiftc -parse-as-library -target "$(uname -m)-apple-macosx14.4" \
    -o "$app/Contents/MacOS/window" scripts/program-sound-trial/*.swift
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>dev.yapp.soundtrial4</string>
  <key>CFBundleName</key><string>Sound trial 4</string>
  <key>CFBundleExecutable</key><string>window</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>LSMinimumSystemVersion</key><string>14.4</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSAudioCaptureUsageDescription</key><string>Measures how loud the player you choose is, and keeps no sound.</string>
</dict>
</plist>
PLIST
codesign --force --sign - "$app/Contents/MacOS/trial"
codesign --force --sign - "$app"

# Opened as an app, so that macOS asks for this one and not for the Terminal. The window is one
# way; the other talks in the Terminal, if the window doesn't open or `terminal` is asked for.
cat > "$into/start-sound-trial.sh" <<'START'
#!/usr/bin/env bash
app="$(cd "$(dirname "$0")" && pwd)/Sound trial 4.app"
if [ "${1:-}" != terminal ]; then
    open -n "$app" && exit
    echo "The window didn't open. Here instead:"
fi
exec open -W -n --stdin "$(tty)" --stdout "$(tty)" --stderr "$(tty)" "$app" --args terminal
START
chmod +x "$into/start-sound-trial.sh"
echo "made. To start it: bash '$into/start-sound-trial.sh', or open 'Sound trial 4' there."
