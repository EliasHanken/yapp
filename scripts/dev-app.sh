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
  cargo build -q -p yapp-gpui
fi

app="target/debug/YAPP Dev.app"
mkdir -p "$app/Contents/MacOS"
# A clone on APFS: instant, and the bundle holds a real file (a symlink
# would make macOS resolve the binary outside the bundle).
cp -c target/debug/yapp-gpui "$app/Contents/MacOS/yapp-gpui" 2>/dev/null \
  || cp target/debug/yapp-gpui "$app/Contents/MacOS/yapp-gpui"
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
  <key>NSMicrophoneUsageDescription</key><string>YAPP sends your voice to the people in your voice channel.</string>
</dict>
</plist>
PLIST
# Sign the whole bundle (ad hoc: no certificate, nothing leaves the machine). The
# linker signs only the binary, under its own name, and macOS ties notification
# permission to a signed bundle: without this, it refuses notifications without asking.
codesign --force --sign - "$app" >/dev/null 2>&1 || echo "warning: could not sign $app" >&2
echo "$app"
