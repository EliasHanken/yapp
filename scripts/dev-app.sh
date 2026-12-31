#!/usr/bin/env bash
# Wraps the debug desktop build in a minimal macOS app bundle,
# target/debug/YAPP Dev.app, so macOS treats it as an app: it gets a
# bundle id (dev.yapp.desktop.dev), and accessibility and
# screen-capture tools can find it. Development only; not a release
# bundle (no icon, no signing).
#
# Usage: scripts/dev-app.sh            build, then wrap
#        scripts/dev-app.sh --no-build wrap the existing build
# Run the app with the usual YAPP_* variables:
#   YAPP_SERVER=... "target/debug/YAPP Dev.app/Contents/MacOS/yapp-gpui"
set -euo pipefail

cd "$(dirname "$0")/.."
[[ "$(uname)" == Darwin ]] || { echo "dev-app.sh is for macOS" >&2; exit 1; }
if [[ "${1:-}" != --no-build ]]; then
  scripts/libwebrtc.sh >/dev/null  # the checked libwebrtc voice links against
  cargo build -q -p yapp-gpui -p yapp-term
  # By itself, as in the release: together they'd share what each asks of a crate.
  cargo build -q -p yapp-game
  cargo build -q -p yapp-panel
fi

app="target/debug/YAPP Dev.app"
mkdir -p "$app/Contents/MacOS"
# A clone on APFS: instant, and the bundle holds a real file (a symlink
# would make macOS resolve the binary outside the bundle).
cp -c target/debug/yapp-gpui "$app/Contents/MacOS/yapp-gpui" 2>/dev/null \
  || cp target/debug/yapp-gpui "$app/Contents/MacOS/yapp-gpui"
# Beside it, as in the release: what shares a terminal in a call, a game's window, and what
# keeps a panel going.
for program in yapp-term yapp-game yapp-panel; do
  if [ -f "target/debug/$program" ]; then
    cp "target/debug/$program" "$app/Contents/MacOS/$program"
  fi
done
# Speech to text for more languages. Without Xcode 26 the app has fewer, and nothing else changes.
speech="$app/Contents/Frameworks/libyapp_speech.dylib"
scripts/speech-macos.sh "$speech" >&2 || { rm -f "$speech"; echo "warning: no Norwegian speech in this build" >&2; }
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>dev.yapp.desktop.dev</string>
  <key>CFBundleName</key><string>YAPP Dev</string>
  <key>CFBundleExecutable</key><string>yapp-gpui</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleVersion</key><string>0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>YAPP sends your voice to the people in your voice channel. While you hold the key to ask a bot or an agent, they don't hear you, and this Mac turns what you say into text instead.</string>
  <key>NSSpeechRecognitionUsageDescription</key><string>While you hold the key or button to ask a bot or an agent, YAPP turns what you say into text. YAPP has this Mac do it by itself, and never sends your voice anywhere for it.</string>
  <key>NSCameraUsageDescription</key><string>YAPP uses your camera only when you turn it on, to show you to the people in your call.</string>
  <key>NSAudioCaptureUsageDescription</key><string>YAPP records what one program plays only while you share its sound, for the people in your call who listen.</string>
  <key>NSLocalNetworkUsageDescription</key><string>YAPP reaches a computer on your own network when your server runs there, or when the person you're in a call with is there too.</string>
</dict>
</plist>
PLIST
# Sign the whole bundle. The linker signs only the binary, under its own name, and
# macOS ties notification permission to a signed bundle: without this, it refuses
# notifications without asking.
#
# With an Apple Development certificate in the keychain (or YAPP_DEV_SIGN_IDENTITY),
# every build carries the same signing identity, so permissions granted to YAPP Dev
# (notifications, screen capture, tools that drive the app) survive a rebuild. Without
# one it signs ad hoc: no certificate, and each build looks like a new app. Either way
# nothing leaves the machine.
identity="${YAPP_DEV_SIGN_IDENTITY:-$(security find-identity -v -p codesigning 2>/dev/null |
    sed -n 's/.*"\(Apple Development: [^"]*\)".*/\1/p' | head -n 1)}"
[ ! -f "$speech" ] || codesign --force --sign "${identity:--}" "$speech" >/dev/null 2>&1 || true
if [ -z "$identity" ] || ! codesign --force --sign "$identity" "$app" >/dev/null 2>&1; then
    codesign --force --sign - "$app" >/dev/null 2>&1 || echo "warning: could not sign $app" >&2
fi
echo "$app"
