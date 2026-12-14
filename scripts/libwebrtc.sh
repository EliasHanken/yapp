#!/usr/bin/env bash
# Fetch LiveKit's prebuilt libwebrtc for this machine, check it against the SHA-256 that
# GitHub published for it, and unpack it where .cargo/config.toml's LK_CUSTOM_WEBRTC
# points (.libwebrtc/<tag>). Prints that directory.
#
# Why: the `livekit` crate's build script would download the same zip itself, over HTTPS
# but without checking a hash, and release assets can be replaced
# (docs/research/livekit-spike.md, section 6). scripts/check.sh and CI run this first.
# A copy that cargo downloaded on its own (no `.sha256` stamp) is replaced.
#
# Usage: scripts/libwebrtc.sh            # prints the directory
# Env:   YAPP_WEBRTC_DOWNLOADS=<dir>     # where the zip is kept (CI caches it)
set -euo pipefail
cd "$(dirname "$0")/.."

# Must match WEBRTC_TAG in webrtc-sys-build, which `livekit = "=0.13.0"` pins (0.3.22).
# Bumping livekit: take the new tag from webrtc-sys-build's src/lib.rs and the digests
# from `gh api repos/livekit/rust-sdks/releases/tags/<tag> --jq '.assets[] | .name, .digest'`.
TAG=webrtc-a6e4448

case "$(uname -s)-$(uname -m)" in
    Darwin-arm64)
        triple=mac-arm64-release
        sha=60a360bf5789ba95d3291b5f6686c4356cf64592f4bd41373ee59c6f45044546 ;;
    Darwin-x86_64)
        triple=mac-x64-release
        sha=201fcf2792e0a76bb8a33d3d64f455fbb1984b1da48dadb3ae812352966f229a ;;
    Linux-x86_64)
        triple=linux-x64-release
        sha=f132b5744dc5b3d0a4a5cf5e06b8331a0a71fc955e73901cacb9f0ca027031fa ;;
    Linux-aarch64)
        triple=linux-arm64-release
        sha=a64d2f14e125e51ceb7a855527401df0d3fce21772c67e2aef95afff0caebdf3 ;;
    MINGW*-x86_64 | MSYS*-x86_64 | CYGWIN*-x86_64)
        triple=win-x64-release
        sha=464c2aff2ff84f78e08c205a21cff82ef093a2532cf0bd800bb34347a0f0360c ;;
    *)
        echo "libwebrtc.sh: no prebuilt libwebrtc for $(uname -s) $(uname -m)" >&2
        exit 1 ;;
esac

dest=".libwebrtc/$TAG"
if [[ -f "$dest/.sha256" && "$(cat "$dest/.sha256")" == "$sha" ]]; then
    echo "$PWD/$dest"
    exit 0
fi

sha256() {
    if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi |
        cut -d' ' -f1
}

downloads="${YAPP_WEBRTC_DOWNLOADS:-.libwebrtc/downloads}"
zip="$downloads/webrtc-$triple-$TAG.zip"
mkdir -p "$downloads"
if [[ ! -f "$zip" || "$(sha256 "$zip")" != "$sha" ]]; then
    echo "libwebrtc.sh: downloading $triple ($TAG)" >&2
    curl -fsSL --retry 3 -o "$zip.part" \
        "https://github.com/livekit/rust-sdks/releases/download/$TAG/webrtc-$triple.zip"
    mv "$zip.part" "$zip"
fi
actual="$(sha256 "$zip")"
if [[ "$actual" != "$sha" ]]; then
    rm -f "$zip"
    echo "libwebrtc.sh: $zip has SHA-256 $actual, expected $sha; deleted it" >&2
    exit 1
fi

# The zip holds one folder named after the triple; it becomes $dest.
tmp=".libwebrtc/.unpacking"
rm -rf "$tmp" "$dest"
mkdir -p "$tmp"
if command -v unzip >/dev/null; then
    unzip -q "$zip" -d "$tmp"
else
    7z x -bd -y -o"$tmp" "$zip" >/dev/null
fi
mv "$tmp/$triple" "$dest"
rm -rf "$tmp"
echo "$sha" > "$dest/.sha256"
echo "$PWD/$dest"
