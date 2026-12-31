#!/usr/bin/env bash
# Builds the macOS release of YAPP (beta slice 2): YAPP.app, signed with the founder's
# Developer ID under the hardened runtime, notarized, stapled and checked, inside a DMG
# that is signed, notarized and stapled too. Runs on the founder's Mac (docs/ops/releasing.md).
#
#   YAPP_SIGN_IDENTITY="Developer ID Application: <name> (<team id>)" scripts/release-macos.sh
#   scripts/release-macos.sh --dry-run
#
# Credentials never pass through this script: the signing key stays in the keychain
# (codesign asks for it there), and notarytool reads the keychain profile the founder
# stored once with `xcrun notarytool store-credentials yapp-notary`. Only the identity's
# name and the profile's name are read, from the environment.
#
# --dry-run needs no certificate and makes no network call: it builds, bundles, checks
# the size, signs ad hoc (`-`, under the same hardened runtime and entitlements), checks
# the signature and makes the DMG, and prints the notarizing, stapling and Gatekeeper
# commands instead of running them.
#
# Environment:
#   YAPP_SIGN_IDENTITY    the Developer ID Application identity (not needed for --dry-run)
#   YAPP_NOTARY_PROFILE   the notarytool keychain profile (default: yapp-notary)
#   YAPP_RELEASE_BINARY   bundle this binary, and the yapp-term, yapp-game and
#                         yapp-panel beside it, instead of building (--dry-run only: the offline checks)
#   YAPP_RELEASE_OUT      where to put everything (default: target/release-macos)
#   YAPP_UPDATE_SOURCE    where the app looks for updates (https, ends in /); needed
#                         for a real release
#   YAPP_UPDATE_KEY       the public key the app trusts for updates (base64); needed
#                         for a real release
#   YAPP_UPDATE_NEXT_KEY  the next public key, if there is one (optional)
#
# A real release is built with YAPP_TEAM_ID, the team ID at the end of
# YAPP_SIGN_IDENTITY, so the app requires our team's signature of every update it
# installs (ADR-0018). A dry run has no team: its app says "unsigned build" and doesn't
# update itself.
set -euo pipefail
cd "$(dirname "$0")/.."

dry_run=no
for arg in "$@"; do
    case "$arg" in
        --dry-run) dry_run=yes ;;
        *) echo "usage: scripts/release-macos.sh [--dry-run]" >&2; exit 2 ;;
    esac
done
[ "$(uname)" = Darwin ] || { echo "release-macos.sh is for macOS" >&2; exit 1; }

# shellcheck source=../packaging/size-budget.env
. packaging/size-budget.env
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' apps/desktop-gpui/Cargo.toml | head -n1)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]] \
    || { echo "no version in apps/desktop-gpui/Cargo.toml" >&2; exit 1; }
arch=$(uname -m)
name="YAPP-$version-macos-$arch"
out=${YAPP_RELEASE_OUT:-target/release-macos}
app="$out/YAPP.app"
entitlements=packaging/macos/YAPP.entitlements
profile=${YAPP_NOTARY_PROFILE:-yapp-notary}
[[ $profile =~ ^[A-Za-z0-9._-]+$ ]] || { echo "YAPP_NOTARY_PROFILE: a profile name" >&2; exit 1; }

# What the app is built with for updates (crates/client-core/src/updater): public
# values, compiled in. A real release refuses to go without them.
# shellcheck source=scripts/lib/update-env.sh
. scripts/lib/update-env.sh
build_env=()
update_env() { # name pattern what
    local value=${!1:-}
    if [ -z "$value" ]; then
        [ "$dry_run" = yes ] || [ "$1" = YAPP_UPDATE_NEXT_KEY ] \
            || { echo "set $1 to $3 (docs/ops/releasing.md)" >&2; exit 1; }
        return 0
    fi
    [[ $value =~ $2 ]] || { echo "$1: $3" >&2; exit 1; }
    build_env+=("$1=$value")
}
update_envs() {
    update_env YAPP_UPDATE_SOURCE "$update_source_re" "the update source, an https URL ending in /"
    update_env YAPP_UPDATE_KEY "$update_key_re" "the update key the app trusts (base64)"
    update_env YAPP_UPDATE_NEXT_KEY "$update_key_re" "the next update key (base64)"
}

if [ "$dry_run" = yes ]; then
    identity=-
    update_envs
else
    # A real release signs only what this run builds, from a clean tree.
    [ -z "${YAPP_RELEASE_BINARY:-}" ] \
        || { echo "YAPP_RELEASE_BINARY is for --dry-run only: unset it" >&2; exit 1; }
    update_envs
    identity=${YAPP_SIGN_IDENTITY:-}
    [[ $identity == "Developer ID Application: "* ]] || {
        echo "set YAPP_SIGN_IDENTITY to the Developer ID Application identity" >&2
        echo "(security find-identity -v -p codesigning lists it; docs/ops/releasing.md)" >&2
        exit 1; }
    # The team ID ends the identity's name: "(ABCDE12345)".
    [[ $identity =~ \(([A-Z0-9]{10})\)$ ]] \
        || { echo "YAPP_SIGN_IDENTITY doesn't end in a team ID, (ABCDE12345)" >&2; exit 1; }
    build_env+=("YAPP_TEAM_ID=${BASH_REMATCH[1]}")
    [ -z "$(git status --porcelain)" ] \
        || { git status --short >&2; echo "the tree has changes: release from a clean checkout" >&2; exit 1; }
    grep -qF "\"$identity\"" <<<"$(security find-identity -v -p codesigning)" \
        || { echo "\"$identity\" isn't in the keychain" >&2; exit 1; }
fi

# Steps that need the founder's credentials or Apple's servers: printed in a dry run.
step() {
    if [ "$dry_run" = yes ]; then
        printf '[dry run, not run]'; printf ' %q' "$@"; printf '\n'
    else
        "$@"
    fi
}

# notarytool's verdict, read from its JSON (an "Invalid" submission is still a
# finished one, so its exit code alone isn't enough; to verify).
notarize() { # file
    if [ "$dry_run" = yes ]; then
        step xcrun notarytool submit "$1" --keychain-profile "$profile" --wait
        return
    fi
    local result status id
    result=$(xcrun notarytool submit "$1" --keychain-profile "$profile" --wait --output-format json)
    status=$(plutil -extract status raw - <<<"$result")
    id=$(plutil -extract id raw - <<<"$result")
    [ "$status" = Accepted ] || {
        echo "notarization of $1: $status. Apple's log: xcrun notarytool log $id --keychain-profile $profile" >&2
        exit 1; }
    echo "notarized $1 ($id)"
}

# The commit this builds, and (for a real release) the one CI built the Windows and
# Linux assets from: the draft release's target, if the draft exists yet. Release
# metadata only; a dry run stays offline.
head=$(git rev-parse HEAD)
echo "==> commit $head"
if [ "$dry_run" = no ]; then
    if command -v gh >/dev/null && target=$(gh release view "desktop-v$version" \
            --json targetCommitish --jq .targetCommitish 2>/dev/null); then
        [ "$target" = "$head" ] || {
            echo "the draft desktop-v$version was built from $target, this is $head" >&2
            exit 1; }
    else
        echo "no draft desktop-v$version to compare with (or no gh): check the commit by hand" >&2
    fi
fi

echo "==> build ($version, $arch)"
if [ -n "${YAPP_RELEASE_BINARY:-}" ]; then
    binary=$YAPP_RELEASE_BINARY
    helper=$(dirname "$binary")/yapp-term
    game=$(dirname "$binary")/yapp-game
    panel=$(dirname "$binary")/yapp-panel
    dsym=''
else
    # What ships uses Metal shaders compiled at build time, which needs Xcode's Metal
    # Toolchain (docs/ops/releasing.md); compiling them at every launch is slower.
    features=(--no-default-features)
    if ! grep -q "Status: installed" <<<"$(xcodebuild -showComponent MetalToolchain 2>/dev/null)"; then
        [ "$dry_run" = yes ] || {
            echo "Xcode's Metal Toolchain isn't installed (docs/ops/releasing.md, one-time steps)" >&2
            exit 1; }
        echo "warning: no Metal Toolchain; this dry run compiles shaders at launch instead" >&2
        features=()
    fi
    scripts/libwebrtc.sh >/dev/null
    [ ${#build_env[@]} -gt 0 ] || echo "note: built without an update source: this app won't check for updates" >&2
    nice -n 19 env CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}" ${build_env[@]+"${build_env[@]}"} \
        cargo build --profile dist --locked -p yapp-desktop -p yapp-term ${features[@]+"${features[@]}"}
    # By itself: built together, the app would get parts of crates only the web view needs.
    nice -n 19 env CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}" \
        cargo build --profile dist-game --locked -p yapp-game
    nice -n 19 env CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}" \
        cargo build --profile dist-panel --locked -p yapp-panel --bin yapp-panel
    binary=target/dist/yapp-desktop
    helper=target/dist/yapp-term
    game=target/dist-game/yapp-game
    panel=target/dist-panel/yapp-panel
    dsym=target/dist/yapp-desktop.dSYM
fi

echo "==> bundle"
rm -rf "$out"
mkdir -p "$app/Contents/MacOS"
cp "$binary" "$app/Contents/MacOS/yapp-gpui"
# Shares a terminal in a call; people start it in their own terminal.
cp "$helper" "$app/Contents/MacOS/yapp-term"
# A web game's window; only the app starts it.
cp "$game" "$app/Contents/MacOS/yapp-game"
# Keeps a person's panel going; the app copies it to its data folder, and people start that.
cp "$panel" "$app/Contents/MacOS/yapp-panel"
# Speech to text for more languages, which the app opens on macOS 26 and later only.
speech="$app/Contents/Frameworks/libyapp_speech.dylib"
if scripts/speech-macos.sh "$speech"; then
    scripts/speech-macos.sh --check "$app"
elif [ $? -eq 3 ] && [ -n "${YAPP_RELEASE_BINARY:-}" ]; then
    # Only packaging/check.sh, with stand-ins: a release has it, or there's no release.
    echo "note: no macOS 26 SDK, so this app is without libyapp_speech.dylib" >&2
else
    echo "no libyapp_speech.dylib, and a release needs it (docs/ops/releasing.md)" >&2
    exit 1
fi
for program in "$app"/Contents/MacOS/*; do
    # What the game window's `trial` feature says as it starts (apps/game-window).
    ! grep -q "yapp-game: a trial, never for a release" "$program" \
        || { echo "$program is a trial build of the game window" >&2; exit 1; }
done
sed "s/@@VERSION@@/$version/g" packaging/macos/Info.plist > "$app/Contents/Info.plist"
plutil -lint -s "$app/Contents/Info.plist"
bundle_id=$(plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist")
[ "$bundle_id" != dev.yapp.desktop.dev ] || { echo "the release must not use the dev bundle id" >&2; exit 1; }
for usage in NSMicrophoneUsageDescription NSCameraUsageDescription NSLocalNetworkUsageDescription NSAudioCaptureUsageDescription NSSpeechRecognitionUsageDescription; do
    plutil -extract "$usage" raw "$app/Contents/Info.plist" >/dev/null \
        || { echo "Info.plist has no $usage" >&2; exit 1; }
done
# Symbols for crash reports (beta slice 8): kept with the release, never shipped.
if [ -n "$dsym" ] && [ -d "$dsym" ]; then cp -RL "$dsym" "$out/$name.dSYM"; fi   # cargo leaves a link

echo "==> size"
bytes=$(find "$app" -type f -exec stat -f %z {} + | awk '{ s += $1 } END { print s + 0 }')
size=$(awk -v b="$bytes" 'BEGIN { printf "%.1f", b / 1e6 }')
echo "YAPP.app: $size MB installed (budget $YAPP_APP_BUDGET_MB MB)"
echo "$bytes" > "$out/$name.size-bytes"
[ "$bytes" -le $((YAPP_APP_BUDGET_MB * 1000000)) ] || {
    echo "over the size budget: $size MB > $YAPP_APP_BUDGET_MB MB (packaging/size-budget.env)" >&2
    exit 1; }

echo "==> sign ($([ "$dry_run" = yes ] && echo "ad hoc" || echo "$identity"))"
sign_args=(--force --options runtime --sign "$identity")
[ "$dry_run" = yes ] || sign_args=(--timestamp "${sign_args[@]}")
# What is inside comes first. It needs no microphone and no camera, so no entitlements.
codesign "${sign_args[@]}" --identifier dev.yapp.desktop.term "$app/Contents/MacOS/yapp-term"
codesign "${sign_args[@]}" --identifier dev.yapp.desktop.game "$app/Contents/MacOS/yapp-game"
codesign "${sign_args[@]}" --identifier dev.yapp.desktop.panel "$app/Contents/MacOS/yapp-panel"
[ ! -f "$speech" ] || codesign "${sign_args[@]}" --identifier dev.yapp.desktop.speech "$speech"
codesign "${sign_args[@]}" --entitlements "$entitlements" "$app"
codesign --verify --deep --strict --verbose=2 "$app"
signed_entitlements=$(codesign --display --entitlements - --xml "$app" 2>/dev/null)
for entitlement in com.apple.security.device.audio-input com.apple.security.device.camera; do
    grep -q "$entitlement" <<<"$signed_entitlements" \
        || { echo "the signature doesn't carry $entitlement" >&2; exit 1; }
done
for signed in "$app" "$app"/Contents/MacOS/yapp-{term,game,panel} "$speech"; do
    [ -e "$signed" ] || continue   # the library, where it can't be built
    grep -q 'flags=.*runtime' <<<"$(codesign --display --verbose=2 "$signed" 2>&1)" \
        || { echo "the signature of $signed isn't under the hardened runtime" >&2; exit 1; }
done

echo "==> notarize and staple the app"
ditto -c -k --keepParent "$app" "$out/$name-app.zip"
notarize "$out/$name-app.zip"
rm -f "$out/$name-app.zip"
step xcrun stapler staple "$app"
step xcrun stapler validate "$app"
step spctl --assess -vv --type execute "$app"

echo "==> DMG"
# macOS sometimes has the image busy for a moment; the app beside it took a quarter of an hour.
for try in 1 2 3; do
    ! hdiutil create -volname YAPP -srcfolder "$app" -ov -format UDZO "$out/$name.dmg" || break
    [ "$try" -lt 3 ] || { echo "error: no DMG after $try tries" >&2; exit 1; }
    sleep $((try * 5))
done
step codesign --force --timestamp --sign "$identity" "$out/$name.dmg"
notarize "$out/$name.dmg"
step xcrun stapler staple "$out/$name.dmg"
step xcrun stapler validate "$out/$name.dmg"
step spctl --assess -vv --type open --context context:primary-signature "$out/$name.dmg"

(cd "$out" && shasum -a 256 "$name.dmg" > "$name.dmg.sha256")
echo "==> done: $out/$name.dmg ($size MB installed)"
cat "$out/$name.dmg.sha256"
if [ "$dry_run" = no ]; then
    echo "Next (docs/ops/releasing.md): gh release upload desktop-v$version $out/$name.dmg $out/$name.dmg.sha256"
fi
