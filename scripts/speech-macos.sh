#!/usr/bin/env bash
# Builds libyapp_speech.dylib, the small Swift library with macOS 26's speech recognition, for
# Norwegian and other languages the older one lacks (crates/media-livekit/swift/Speech.swift).
#
# Usage: scripts/speech-macos.sh <the library to write>
#        scripts/speech-macos.sh --check <the .app it's in>
#        scripts/speech-macos.sh --test
#
# Ends with 3 where there's no macOS 26 SDK (Xcode 26) to build it with.
#
# The app starts on macOS 11, where this library can't be opened and Swift's own libraries aren't
# all there. So the app mustn't be linked with either: it opens the library itself, on macOS 26 and
# later (crates/media-livekit/src/speech/mac/apple.rs). `--check` says so of a finished bundle.
#
# `--test` builds it with a made-up recognizer in it, and has crates/media-livekit/swift/test.c
# begin and throw away many of them: no model, no microphone, and nothing that macOS asks about.
set -euo pipefail

cd "$(dirname "$0")/.."
name=libyapp_speech.dylib
oldest=26.0

if [ "${1:-}" = --check ]; then
    app=$2
    library="$app/Contents/Frameworks/$name"
    [ -f "$library" ] || { echo "$app has no $name" >&2; exit 1; }
    for program in "$app"/Contents/MacOS/*; do
        linked=$(otool -L "$program" 2>/dev/null) || continue   # a stand-in, in packaging/check.sh
        ! grep -qE "$name|libswift_Concurrency|@rpath/" <<<"$linked" || {
            echo "$program is linked with a library that macOS 11 doesn't have:" >&2
            grep -E "$name|libswift_Concurrency|@rpath/" <<<"$linked" >&2
            exit 1; }
    done
    grep -q "minos $oldest\$" <<<"$(vtool -show-build "$library")" \
        || { echo "$name isn't for macOS $oldest and later" >&2; exit 1; }
    # From the system alone: nothing of Swift's is carried along.
    ! tail -n +2 <<<"$(otool -L "$library")" | grep -vE "$name|^[[:space:]]*(/usr/lib|/System/Library)/" >&2 \
        || { echo "$name needs more than macOS has" >&2; exit 1; }
    ! grep -q yapp_speech_is_made_up <<<"$(nm -gU "$library")" \
        || { echo "$name has the made-up recognizer of its test in it" >&2; exit 1; }
    exit 0
fi

out=${1:?"where to write $name"}
sdk=$(xcrun --sdk macosx --show-sdk-version 2>/dev/null || true)
[ "${sdk%%.*}" -ge 26 ] 2>/dev/null || {
    echo "$name takes the macOS 26 SDK or later (Xcode 26), this is ${sdk:-none}" >&2
    exit 3; }
made=$(mktemp -d)
trap 'rm -rf "$made"' EXIT
flags=()
[ "$out" != --test ] || flags=(-D YAPP_SPEECH_MADE_UP)
xcrun --sdk macosx swiftc -swift-version 6 -parse-as-library -O -warnings-as-errors \
    -target "$(uname -m | sed s/aarch64/arm64/)-apple-macos$oldest" \
    ${flags[@]+"${flags[@]}"} -module-name YappSpeech -emit-library -Xlinker -install_name -Xlinker "@rpath/$name" \
    -o "$made/$name" crates/media-livekit/swift/Speech.swift
strip -x "$made/$name"
for function in look fetch begin hear finish drop; do
    grep -q " T _yapp_speech_$function\$" <<<"$(nm -gU "$made/$name")" \
        || { echo "$name has no yapp_speech_$function" >&2; exit 1; }
done
if [ "$out" = --test ]; then
    xcrun clang -Wall -Werror -O1 -o "$made/test" crates/media-livekit/swift/test.c \
        "$made/$name" -Wl,-rpath,"$made"
    if [ "$(sw_vers -productVersion | cut -d. -f1)" -lt 26 ]; then
        echo "$name builds; only macOS 26 and later can run its test"
        exit 0
    fi
    "$made/test"
    exit
fi
mkdir -p "$(dirname "$out")"
mv "$made/$name" "$out"
