#!/usr/bin/env bash
# Fetch LiveKit's prebuilt libwebrtc for this machine, check it against the SHA-256 that
# GitHub published for it, and unpack it where .cargo/config.toml's LK_CUSTOM_WEBRTC
# points (.libwebrtc/<tag>). Prints that directory.
#
# Why: upstream's build script downloads the same zip itself, over HTTPS but without
# checking a hash, and release assets can be replaced (docs/research/livekit-spike.md,
# section 6). Ours doesn't: without this one's copy the build stops. scripts/check.sh and
# CI run this first. A copy without its `.sha256` stamp is replaced.
#
# Usage: scripts/libwebrtc.sh            # prints the directory
# Env:   YAPP_WEBRTC_DOWNLOADS=<dir>     # where the zip is kept (CI caches it)
set -euo pipefail
cd "$(dirname "$0")/.."

# Must match WEBRTC_TAG in webrtc-sys-build, which `livekit = "=0.13.0"` pins (0.3.22),
# and LK_CUSTOM_WEBRTC in .cargo/config.toml. Bumping livekit: take the new tag from
# webrtc-sys-build's src/lib.rs, and the digests for scripts/libwebrtc.sha256 from
# `gh api repos/livekit/rust-sdks/releases/tags/<tag> --jq '.assets[] | .name, .digest'`.
# crates/media-livekit/build.rs reads the same table: a build fails unless the copy it
# links was checked against it here.
TAG=webrtc-a6e4448

case "$(uname -s)-$(uname -m)" in
    Darwin-arm64) triple=mac-arm64-release ;;
    Darwin-x86_64) triple=mac-x64-release ;;
    Linux-x86_64) triple=linux-x64-release ;;
    Linux-aarch64) triple=linux-arm64-release ;;
    MINGW*-x86_64 | MSYS*-x86_64 | CYGWIN*-x86_64) triple=win-x64-release ;;
    *)
        echo "libwebrtc.sh: no prebuilt libwebrtc for $(uname -s) $(uname -m)" >&2
        exit 1 ;;
esac
sha="$(awk -v zip="webrtc-$triple.zip" '$2 == zip { print $1 }' scripts/libwebrtc.sha256)"
[[ -n "$sha" ]] || { echo "libwebrtc.sh: no SHA-256 for $triple" >&2; exit 1; }

dest=".libwebrtc/$TAG"
if [[ -f "$dest/.sha256" && "$(cat "$dest/.sha256")" == "$sha" ]]; then
    echo "$PWD/$dest"
    exit 0
fi

# From stdin: given a path with backslashes (Windows), sha256sum escapes its output.
sha256() {
    if command -v sha256sum >/dev/null; then sha256sum; else shasum -a 256; fi <"$1" |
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
elif command -v 7z >/dev/null; then
    7z x -bd -y -o"$tmp" "$zip" >/dev/null
elif [[ -n "${SYSTEMROOT:-}" ]] && command -v cygpath >/dev/null &&
    [[ -x "$(cygpath -u "$SYSTEMROOT")/System32/tar.exe" ]]; then
    # Git for Windows has neither unzip nor 7z (CI's runner has 7z). Windows' own tar is
    # bsdtar, which reads zips; Git Bash's `tar` is GNU tar, which doesn't.
    "$(cygpath -u "$SYSTEMROOT")/System32/tar.exe" -xf "$zip" -C "$tmp"
else
    echo "libwebrtc.sh: can't unpack $zip: install unzip or 7z (on Windows, System32\\tar.exe also works)" >&2
    exit 1
fi
mv "$tmp/$triple" "$dest"
rm -rf "$tmp"
echo "$sha" > "$dest/.sha256"
echo "$PWD/$dest"
